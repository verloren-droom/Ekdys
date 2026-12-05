//! Whole-chain verification after real rotations, refusal, and fresh recovery.
//! Authenticated adversarial states stay private to the fixture's test key.

use super::*;
use crate::authorization::state::{AuthorizationState, PermissionKey, codec::seal};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::PathBuf,
};
use zeroize::Zeroizing;

const BINDING: [u8; 32] = [0x59; 32];

struct Chain {
    root: PathBuf,
    key: AuthorizationKey,
    current_hash: String,
    archives: Vec<PathBuf>,
}

impl Chain {
    fn new(segments: usize) -> Self {
        let mut identifier = [0; 16];
        SystemRandom::new().fill(&mut identifier).unwrap();
        let root = std::env::temp_dir().join(format!(
            "ekdys-authorization-history-{:032x}",
            u128::from_ne_bytes(identifier)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        for name in [
            "current",
            "archives",
            "other",
            "configuration",
            "checkpoint",
        ] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(root.join(name))
                .unwrap();
        }
        let key = AuthorizationKey::new(Zeroizing::new([0x73; 32]));
        let mut current_hash =
            AuthorizationStateStore::initialize(&root.join("current/state.enc"), &key, &BINDING)
                .unwrap();
        let mut archives = Vec::new();
        for segment in 0..segments {
            let mut store = AuthorizationStateStore::load(
                &root.join("current/state.enc"),
                &current_hash,
                &key,
                &BINDING,
            )
            .unwrap();
            for index in 0..MAX_HISTORY_ENTRIES {
                let candidate = match index % 4 {
                    0 => store.prepare_permission(PermissionKey([8; 32]), true, &key),
                    1 => store.prepare(false, &key),
                    2 => store.prepare_permission(PermissionKey([3; 32]), false, &key),
                    _ => store.prepare(true, &key),
                }
                .unwrap();
                store.commit(&candidate, &key).unwrap();
            }
            let old = store.expected_hash();
            let archive = root.join(format!("archives/segment-{segment}.enc"));
            let candidate = store.prepare_rotation(&key, &archive).unwrap();
            drop(store);
            let rotated = AuthorizationStateStore::commit_rotation(
                &root.join("current/state.enc"),
                &old,
                candidate.hash(),
                candidate.ciphertext(),
                &key,
                &BINDING,
                &archive,
            )
            .unwrap();
            current_hash = rotated.expected_hash();
            drop(rotated);
            archives.push(archive);
        }
        Self {
            root,
            key,
            current_hash,
            archives,
        }
    }

    fn current(&self) -> PathBuf {
        self.root.join("current/state.enc")
    }

    fn open(&self) -> AuthorizationStateStore {
        AuthorizationStateStore::load(&self.current(), &self.current_hash, &self.key, &BINDING)
            .unwrap()
    }

    fn paths(&self) -> Vec<&Path> {
        self.archives.iter().rev().map(PathBuf::as_path).collect()
    }

    fn install(&mut self, state: AuthorizationState) {
        let candidate = seal(state, &self.key, &BINDING).unwrap();
        write_private(&self.current(), candidate.ciphertext().as_bytes());
        self.current_hash = candidate.hash().to_owned();
    }

    fn validate(&self, archives: &[&Path]) -> Result<(), &'static str> {
        validate_history_locations(
            archives,
            &[
                &self.current(),
                &self.root.join("configuration/config.json"),
                &self.root.join("checkpoint/checkpoint.json"),
            ],
        )
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root)
            .expect("remove only the owned authorization-history fixture");
    }
}

fn write_private(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap();
}

fn identity(path: &Path) -> (u64, u64, i64, i64, Vec<u8>) {
    let metadata = fs::metadata(path).unwrap();
    (
        metadata.dev(),
        metadata.ino(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        fs::read(path).unwrap(),
    )
}

#[test]
fn two_rotations_verify_all_retained_choices_then_new_current_decisions_and_reopen() {
    let mut chain = Chain::new(2);
    let mut store = chain.open();
    let current = identity(&chain.current());
    let retained: Vec<_> = chain.archives.iter().map(|path| identity(path)).collect();
    let paths = chain.paths();
    chain.validate(&paths).unwrap();
    let receipt = store.verify_history(&chain.key, &paths).unwrap();
    assert_eq!(receipt.revision(), 513);
    assert_eq!(receipt.archive_count(), 2);
    assert_eq!(receipt.events(), 512);
    assert_eq!(receipt.hash(), chain.current_hash);
    assert_eq!(identity(&chain.current()), current);
    assert_eq!(
        chain
            .archives
            .iter()
            .map(|path| identity(path))
            .collect::<Vec<_>>(),
        retained
    );
    assert!(store.state().locked());
    assert_eq!(store.state().decision(PermissionKey([8; 32])), Some(true));
    assert_eq!(store.state().decision(PermissionKey([3; 32])), Some(false));
    let unlock = store.prepare(false, &chain.key).unwrap();
    store.commit(&unlock, &chain.key).unwrap();
    let deny = store
        .prepare_permission(PermissionKey([8; 32]), false, &chain.key)
        .unwrap();
    store.commit(&deny, &chain.key).unwrap();
    let latest = store.verify_history(&chain.key, &paths).unwrap();
    assert_eq!(latest.events(), 514);
    assert_eq!(latest.archive_count(), 2);
    chain.current_hash = latest.hash().to_owned();
    drop(store);
    let mut reopened = chain.open();
    let receipt = reopened.verify_history(&chain.key, &chain.paths()).unwrap();
    assert_eq!(receipt.revision(), 515);
    assert!(!reopened.state().locked());
    assert_eq!(
        reopened.state().decision(PermissionKey([8; 32])),
        Some(false)
    );
    assert_eq!(
        chain
            .archives
            .iter()
            .map(|path| identity(path))
            .collect::<Vec<_>>(),
        retained
    );
}

#[test]
fn missing_reordered_duplicated_and_tampered_archives_do_not_change_current_and_exact_files_recover()
 {
    let chain = Chain::new(2);
    let mut store = chain.open();
    let before = identity(&chain.current());
    let paths = chain.paths();
    assert_eq!(
        store.verify_history(&chain.key, &paths[..1]).err(),
        Some("authorization_history_incomplete")
    );
    assert_eq!(
        store
            .verify_history(&chain.key, &[paths[0], paths[1], paths[1]])
            .err(),
        Some("authorization_history_incomplete")
    );
    assert_eq!(
        store
            .verify_history(&chain.key, &[paths[1], paths[0]])
            .err(),
        Some("authorization_state_mismatch")
    );
    assert_eq!(
        store
            .verify_history(&chain.key, &[paths[0], paths[0]])
            .err(),
        Some("authorization_history_invalid_target")
    );
    let saved = fs::read(paths[1]).unwrap();
    fs::remove_file(paths[1]).unwrap();
    assert_eq!(
        store.verify_history(&chain.key, &paths).err(),
        Some("authorization_archive_unavailable")
    );
    write_private(paths[1], &saved);
    let mut tampered = saved.clone();
    tampered[20] = if tampered[20] == b'a' { b'b' } else { b'a' };
    write_private(paths[1], &tampered);
    assert_eq!(
        store.verify_history(&chain.key, &paths).err(),
        Some("authorization_state_mismatch")
    );
    write_private(paths[1], &saved[..saved.len() - 1]);
    assert_eq!(
        store.verify_history(&chain.key, &paths).err(),
        Some("invalid_authorization_state")
    );
    write_private(paths[1], &saved);
    assert_eq!(identity(&chain.current()), before);
    assert_eq!(
        store.verify_history(&chain.key, &paths).unwrap().events(),
        512
    );
    let next = store.prepare(false, &chain.key).unwrap();
    store.commit(&next, &chain.key).unwrap();
    assert!(!store.state().locked());
}

#[test]
fn authenticated_baseline_changes_nonfull_predecessors_and_cross_bound_envelopes_refuse() {
    let mut chain = Chain::new(1);
    let store = chain.open();
    let original = store.state().clone();
    drop(store);
    for change in 0..4 {
        let mut state = original.clone();
        match change {
            0 => state.baseline_locked = !state.baseline_locked,
            1 => state.baseline_decisions[0].1 = !state.baseline_decisions[0].1,
            2 => state.baseline_decisions.swap(0, 1),
            _ => {
                state.baseline_decisions.pop();
            }
        }
        chain.install(state);
        let mut owner = chain.open();
        let before = identity(&chain.current());
        assert_eq!(
            owner.verify_history(&chain.key, &chain.paths()).err(),
            Some("authorization_history_transition_invalid")
        );
        assert_eq!(identity(&chain.current()), before);
        owner.verify_current(&chain.key).unwrap();
    }
    let path = chain.archives[0].clone();
    let archived = fs::read_to_string(&path).unwrap();
    let previous = open(
        &archived,
        &super::super::hash(&archived),
        &chain.key,
        &BINDING,
    )
    .unwrap();
    let mut short = previous.clone();
    short.history.pop();
    let shortened = seal(short, &chain.key, &BINDING).unwrap();
    write_private(&path, shortened.ciphertext().as_bytes());
    let mut successor = original.clone();
    successor.previous_hash = super::super::decode_hash(shortened.hash()).unwrap();
    successor.previous_segment_hash = successor.previous_hash;
    chain.install(successor);
    assert_eq!(
        chain
            .open()
            .verify_history(&chain.key, &chain.paths())
            .err(),
        Some("authorization_history_transition_invalid")
    );
    for wrong_key in [false, true] {
        let other_key = AuthorizationKey::new(Zeroizing::new([0x74; 32]));
        let foreign = seal(
            previous.clone(),
            if wrong_key { &other_key } else { &chain.key },
            if wrong_key { &BINDING } else { &[0x58; 32] },
        )
        .unwrap();
        write_private(&path, foreign.ciphertext().as_bytes());
        let mut successor = original.clone();
        successor.previous_hash = super::super::decode_hash(foreign.hash()).unwrap();
        successor.previous_segment_hash = successor.previous_hash;
        chain.install(successor);
        assert_eq!(
            chain
                .open()
                .verify_history(&chain.key, &chain.paths())
                .err(),
            Some("authorization_state_integrity")
        );
    }
    write_private(&path, archived.as_bytes());
    chain.install(original);
    assert_eq!(
        chain
            .open()
            .verify_history(&chain.key, &chain.paths())
            .unwrap()
            .events(),
        256
    );
}

#[test]
fn explicit_locations_hold_one_archive_lease_and_reject_aliases_links_and_overlimit_before_recovery()
 {
    let chain = Chain::new(1);
    let mut store = chain.open();
    let path = chain.archives[0].as_path();
    let paths = [path];
    let other = chain.root.join("other/segment.enc");
    fs::copy(path, &other).unwrap();
    assert_eq!(
        chain.validate(&[path, &other]),
        Err("authorization_history_invalid_target")
    );
    let first_owner = Target::open(path, Role::AuthorizationArchive).unwrap();
    first_owner.lock().unwrap();
    assert_eq!(
        store.verify_history(&chain.key, &paths).err(),
        Some("authorization_archive_busy")
    );
    drop(first_owner);
    let link = chain.root.join("archives/link.enc");
    symlink(path, &link).unwrap();
    assert_eq!(
        store.verify_history(&chain.key, &[&link]).err(),
        Some("authorization_archive_invalid_target")
    );
    fs::remove_file(&link).unwrap();
    fs::hard_link(path, &link).unwrap();
    assert_eq!(
        store.verify_history(&chain.key, &paths).err(),
        Some("authorization_archive_invalid_target")
    );
    fs::remove_file(&link).unwrap();
    let excessive = vec![path; MAX_HISTORY_ARCHIVES + 1];
    assert_eq!(
        chain.validate(&excessive),
        Err("authorization_history_capacity")
    );
    assert_eq!(
        store.verify_history(&chain.key, &excessive).err(),
        Some("authorization_history_capacity")
    );
    let alias = chain.root.join("archives/./segment-0.enc");
    chain.validate(&[&alias]).unwrap();
    assert_eq!(
        store
            .verify_history(&chain.key, &[&alias])
            .unwrap()
            .events(),
        256
    );
    let current_alias = chain.root.join("current/archive.enc");
    assert_eq!(
        chain.validate(&[&current_alias]),
        Err("authorization_archive_invalid_target")
    );
    assert_eq!(
        store.verify_history(&chain.key, &[&current_alias]).err(),
        Some("authorization_archive_invalid_target")
    );
    store.verify_current(&chain.key).unwrap();
}

#[test]
fn unrotated_history_verifies_without_an_archive_and_drift_retires_only_current_owner() {
    let chain = Chain::new(0);
    let mut store = chain.open();
    let initial = identity(&chain.current());
    chain.validate(&[]).unwrap();
    let receipt = store.verify_history(&chain.key, &[]).unwrap();
    assert_eq!(receipt.revision(), 1);
    assert_eq!(receipt.events(), 0);
    assert_eq!(receipt.archive_count(), 0);
    let candidate = store.prepare(false, &chain.key).unwrap();
    store.commit(&candidate, &chain.key).unwrap();
    assert_eq!(store.verify_history(&chain.key, &[]).unwrap().events(), 1);
    write_private(&chain.current(), &initial.4);
    assert_eq!(
        store.verify_history(&chain.key, &[]).err(),
        Some("authorization_state_mismatch")
    );
    assert_eq!(
        store.verify_history(&chain.key, &[]).err(),
        Some("authorization_state_retired")
    );
    drop(store);
    assert_eq!(
        chain
            .open()
            .verify_history(&chain.key, &[])
            .unwrap()
            .events(),
        0
    );
}

#[test]
fn a_current_requiring_more_than_the_whole_check_budget_is_explicitly_rejected() {
    let mut chain = Chain::new(0);
    let owner = chain.open();
    let mut state = owner.state().clone();
    drop(owner);
    state.base_revision = 1 + (MAX_HISTORY_ARCHIVES as u64 + 1) * MAX_HISTORY_ENTRIES as u64;
    state.previous_hash = [0x82; 32];
    state.previous_segment_hash = state.previous_hash;
    chain.install(state);
    let before = identity(&chain.current());
    let mut owner = chain.open();
    assert_eq!(
        owner.verify_history(&chain.key, &[]).err(),
        Some("authorization_history_capacity")
    );
    owner.verify_current(&chain.key).unwrap();
    assert_eq!(identity(&chain.current()), before);
}
