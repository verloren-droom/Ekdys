#![cfg(all(feature = "sqlcipher", unix))]

//! Maintenance handoff closes the current owner without exposing a writable
//! successor. An external controller still selects the next startup reference.

use ekdys_core::{Capability, Consent, Host, Manifest, Permission};
use ekdys_storage::{Context, DataKey, Limits, MAX_RECORD_BYTES, SealedKey, Store};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use zeroize::Zeroizing;

const PLUGIN: &str = "dev.ekdys.storage-handoff";
const NAMESPACE: &str = "subject:maintenance-owner";
const FIRST: &[u8] = b"EKDYS_HANDOFF_SOURCE_RECORD";
const SECOND: &[u8] = b"EKDYS_HANDOFF_TARGET_RECORD";
const NEXT: &[u8] = b"EKDYS_HANDOFF_FUTURE_RECORD";
static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ekdys-storage-handoff-{}-{sequence}",
            std::process::id()
        ));
        private_directory(&path);
        Self(path)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove only the owned maintenance journey directory");
    }
}

fn private_directory(path: &Path) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
}

struct KeyOwner {
    root: Zeroizing<[u8; 32]>,
    path: PathBuf,
    hash: [u8; 32],
}

impl KeyOwner {
    fn new(directory: &Path, name: &str, context: &Context) -> Self {
        let mut root = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(root.as_mut()).unwrap();
        let sealed = SealedKey::generate(Zeroizing::new(*root), context, 1).unwrap();
        let path = directory.join(format!("{name}.sealed"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(sealed.as_bytes()).unwrap();
        file.sync_all().unwrap();
        File::open(directory).unwrap().sync_all().unwrap();
        Self {
            root,
            path,
            hash: sealed.hash(),
        }
    }

    fn key(&self, context: &Context) -> DataKey {
        SealedKey::open(
            &fs::read(&self.path).unwrap(),
            &self.hash,
            Zeroizing::new(*self.root),
            context,
            1,
        )
        .unwrap()
    }
}

struct Fixture {
    directory: Directory,
    context: Context,
    source: PathBuf,
    source_key: KeyOwner,
}

impl Fixture {
    fn new() -> Self {
        let directory = Directory::new();
        let key_directory = directory.0.join("keys");
        let source_directory = directory.0.join("source");
        private_directory(&key_directory);
        private_directory(&source_directory);
        let mut store_id = [0; 16];
        SystemRandom::new().fill(&mut store_id).unwrap();
        let context = Context::new(
            store_id,
            PLUGIN,
            NAMESPACE,
            Limits::new(4, 4 * MAX_RECORD_BYTES as u64).unwrap(),
        )
        .unwrap();
        let source_key = KeyOwner::new(&key_directory, "source", &context);
        Self {
            directory,
            context,
            source: source_directory.join("records.db"),
            source_key,
        }
    }

    fn target(&self, name: &str) -> (PathBuf, KeyOwner) {
        let directory = self.directory.0.join(name);
        private_directory(&directory);
        let key = KeyOwner::new(&self.directory.0.join("keys"), name, &self.context);
        (directory.join("records.db"), key)
    }

    fn create(&self, host: &Host) -> Store {
        Store::create(
            &self.source,
            self.source_key.key(&self.context),
            self.context.clone(),
            host,
        )
        .unwrap()
    }

    fn copy(&self, source: &mut Store, host: &Host, name: &str) -> (PathBuf, KeyOwner) {
        let (path, key) = self.target(name);
        source
            .begin_copy(host, &path, key.key(&self.context), &|| false)
            .unwrap()
            .commit(host)
            .unwrap()
            .close()
            .unwrap();
        (path, key)
    }

    fn assert_protected(&self, additional_keys: &[&KeyOwner]) {
        let mut keys = vec![&self.source_key];
        keys.extend_from_slice(additional_keys);
        let mut directories = vec![self.directory.0.clone()];
        while let Some(directory) = directories.pop() {
            assert_eq!(fs::metadata(&directory).unwrap().mode() & 0o777, 0o700);
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let metadata = fs::symlink_metadata(&path).unwrap();
                if metadata.is_dir() {
                    directories.push(path);
                    continue;
                }
                assert!(metadata.is_file(), "handoff_unexpected_derived_file");
                assert_eq!(metadata.mode() & 0o777, 0o600);
                assert_eq!(metadata.nlink(), 1);
                let bytes = fs::read(path).unwrap();
                assert!(!bytes.starts_with(b"SQLite format 3\0"));
                for value in [
                    FIRST,
                    SECOND,
                    NEXT,
                    PLUGIN.as_bytes(),
                    NAMESPACE.as_bytes(),
                    &[0xd9; 128],
                ] {
                    assert!(!contains(&bytes, value), "handoff_plaintext_visible");
                }
                for key in &keys {
                    let encoded = hexadecimal(key.root.as_ref());
                    assert!(!contains(&bytes, key.root.as_ref()));
                    assert!(!contains(&bytes, encoded.as_bytes()));
                }
            }
        }
    }
}

fn hexadecimal(bytes: &[u8]) -> Zeroizing<String> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut result = Zeroizing::new(String::with_capacity(bytes.len() * 2));
    for byte in bytes {
        result.push(char::from(DIGITS[usize::from(byte >> 4)]));
        result.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    result
}

fn contains(bytes: &[u8], value: &[u8]) -> bool {
    bytes.windows(value.len()).any(|part| part == value)
}

fn fresh_host() -> Host {
    let mut host = Host::new().unwrap();
    host.install(Manifest {
        format_version: 1,
        description: None,
        repository: None,
        name: PLUGIN.into(),
        version: "0.1.1".into(),
        author: None,
        api_version: 1,
        target: "server".into(),
        main: ekdys_core::PluginEntry::JavaScript,
        dependencies: Vec::new(),
        contributions: Vec::new(),
        resources: Vec::new(),
        resource_packs: None,
        permissions: [Capability::StorageRead, Capability::StorageWrite]
            .into_iter()
            .map(|capability| Permission {
                capability,
                scope: "self".into(),
                purpose: "Hand off synthetic private records during explicit maintenance".into(),
                required: false,
            })
            .collect(),
    })
    .unwrap();
    host.enable(PLUGIN).unwrap();
    host
}

fn decide(host: &mut Host, capability: Capability, consent: Consent) {
    host.decide(PLUGIN, capability, consent, Duration::from_secs(60))
        .unwrap();
}

fn approve(host: &mut Host) {
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        decide(host, capability, Consent::Allow);
    }
}

fn rejected<T>(result: Result<T, &'static str>, expected: &str) {
    assert_eq!(result.err(), Some(expected));
}

fn write(store: &mut Store, host: &Host, id: &str, revision: Option<u64>, value: &[u8]) -> u64 {
    store
        .begin_write(
            host,
            id,
            revision,
            value,
            ekdys_storage::Compression::Disabled,
        )
        .unwrap()
        .commit(host)
        .unwrap()
}

fn expect_record(store: &mut Store, host: &Host, id: &str, revision: u64, value: &[u8]) {
    let record = store
        .begin_read(host, id)
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, revision);
    assert!(record.value.as_slice() == value, "handoff_record_mismatch");
}

fn target_owner(path: &Path, key: &KeyOwner, context: &Context, host: &Host) -> Store {
    Store::open(path, key.key(context), context.clone(), host)
        .expect("target lease and encrypted database remain available to a new explicit owner")
}

#[test]
fn complete_handoff_retires_source_until_close_and_new_target_owner_requires_fresh_grants() {
    let fixture = Fixture::new();
    let mut host = fresh_host();
    approve(&mut host);
    let mut source = fixture.create(&host);
    assert_eq!(write(&mut source, &host, "draft:edited", None, FIRST), 1);
    assert_eq!(write(&mut source, &host, "draft:edited", Some(1), FIRST), 2);
    assert_eq!(
        write(&mut source, &host, "draft:edited", Some(2), SECOND),
        3
    );
    assert_eq!(write(&mut source, &host, "draft:empty", None, b""), 4);
    let attachment = Zeroizing::new(vec![0xd9; MAX_RECORD_BYTES]);
    assert_eq!(
        write(&mut source, &host, "attachment:chunk", None, &attachment),
        5
    );
    assert!(
        fs::metadata(fixture.source.with_file_name("records.db-wal"))
            .unwrap()
            .len()
            > 0
    );
    let (target_path, target_key) = fixture.copy(&mut source, &host, "successor");

    source
        .begin_handoff(
            &host,
            &target_path,
            target_key.key(&fixture.context),
            &|| false,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    rejected(
        source.begin_read(&host, "draft:edited"),
        "storage_unavailable",
    );
    rejected(
        source.begin_write(
            &host,
            "draft:edited",
            Some(3),
            NEXT,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_unavailable",
    );
    rejected(source.lock(), "storage_unavailable");
    rejected(
        source.unlock(fixture.source_key.key(&fixture.context), &host),
        "storage_unavailable",
    );
    rejected(
        source.begin_handoff(
            &host,
            &target_path,
            target_key.key(&fixture.context),
            &|| false,
        ),
        "storage_unavailable",
    );
    rejected(
        Store::open(
            &fixture.source,
            fixture.source_key.key(&fixture.context),
            fixture.context.clone(),
            &host,
        ),
        "storage_busy",
    );
    let target_directory = File::open(target_path.parent().unwrap()).unwrap();
    target_directory
        .try_lock()
        .expect("handoff closed and released its target owner");
    drop(target_directory);
    fixture.assert_protected(&[&target_key]);
    source.close().unwrap();
    drop(source);

    // No Ready target came from commit. The external controller chooses this
    // independently held reference and starts a new Host with fresh decisions.
    let mut next_host = fresh_host();
    let mut target = target_owner(&target_path, &target_key, &fixture.context, &next_host);
    rejected(
        target.begin_read(&next_host, "draft:edited"),
        "permission_denied",
    );
    rejected(
        target.begin_write(
            &next_host,
            "draft:edited",
            Some(3),
            NEXT,
            ekdys_storage::Compression::Disabled,
        ),
        "permission_denied",
    );
    approve(&mut next_host);
    expect_record(&mut target, &next_host, "draft:edited", 3, SECOND);
    expect_record(&mut target, &next_host, "draft:empty", 4, b"");
    expect_record(&mut target, &next_host, "attachment:chunk", 5, &attachment);
    rejected(
        target.begin_write(
            &next_host,
            "draft:edited",
            Some(2),
            NEXT,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_revision_conflict",
    );
    assert_eq!(
        write(&mut target, &next_host, "draft:edited", Some(3), NEXT),
        4
    );
    target.close().unwrap();
    drop(target);
    let mut target = target_owner(&target_path, &target_key, &fixture.context, &next_host);
    expect_record(&mut target, &next_host, "draft:edited", 4, NEXT);
    target.close().unwrap();
    drop(target);

    // Runtime retirement cannot revoke independently retained old files/keys.
    // Choosing this predecessor again is an explicit external policy decision.
    let mut predecessor = Store::open(
        &fixture.source,
        fixture.source_key.key(&fixture.context),
        fixture.context.clone(),
        &next_host,
    )
    .unwrap();
    expect_record(&mut predecessor, &next_host, "draft:edited", 3, SECOND);
    expect_record(
        &mut predecessor,
        &next_host,
        "attachment:chunk",
        5,
        &attachment,
    );
    predecessor.close().unwrap();
    drop(predecessor);
    fixture.assert_protected(&[&target_key]);
}

#[test]
fn stale_copy_and_equal_revision_equal_length_divergence_reject_handoff_without_retiring_source() {
    let fixture = Fixture::new();
    let mut host = fresh_host();
    approve(&mut host);
    let mut source = fixture.create(&host);
    assert_eq!(write(&mut source, &host, "draft:edited", None, FIRST), 1);
    let (stale_path, stale_key) = fixture.copy(&mut source, &host, "stale");
    assert_eq!(
        write(&mut source, &host, "draft:edited", Some(1), SECOND),
        2
    );
    rejected(
        source.begin_handoff(&host, &stale_path, stale_key.key(&fixture.context), &|| {
            false
        }),
        "storage_copy_mismatch",
    );
    expect_record(&mut source, &host, "draft:edited", 2, SECOND);
    assert_eq!(write(&mut source, &host, "draft:edited", Some(2), FIRST), 3);
    let mut stale = target_owner(&stale_path, &stale_key, &fixture.context, &host);
    expect_record(&mut stale, &host, "draft:edited", 1, FIRST);
    stale.close().unwrap();
    drop(stale);

    let (diverged_path, diverged_key) = fixture.copy(&mut source, &host, "diverged");
    assert_eq!(FIRST.len(), SECOND.len());
    // Both sides perform exactly one legal, equal-length update. Context,
    // global revision, counts, byte usage and record revision now all match.
    assert_eq!(write(&mut source, &host, "draft:edited", Some(3), FIRST), 4);
    let mut diverged = target_owner(&diverged_path, &diverged_key, &fixture.context, &host);
    assert_eq!(
        write(&mut diverged, &host, "draft:edited", Some(3), SECOND),
        4
    );
    diverged.close().unwrap();
    drop(diverged);
    rejected(
        source.begin_handoff(
            &host,
            &diverged_path,
            diverged_key.key(&fixture.context),
            &|| false,
        ),
        "storage_copy_mismatch",
    );
    expect_record(&mut source, &host, "draft:edited", 4, FIRST);
    assert_eq!(write(&mut source, &host, "draft:edited", Some(4), NEXT), 5);
    let mut diverged = target_owner(&diverged_path, &diverged_key, &fixture.context, &host);
    expect_record(&mut diverged, &host, "draft:edited", 4, SECOND);
    diverged.close().unwrap();
    drop(diverged);
    source.close().unwrap();
    drop(source);
    let mut reopened = Store::open(
        &fixture.source,
        fixture.source_key.key(&fixture.context),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    expect_record(&mut reopened, &host, "draft:edited", 5, NEXT);
    reopened.close().unwrap();
    drop(reopened);
    fixture.assert_protected(&[&stale_key, &diverged_key]);
}

#[test]
fn revocation_foreign_host_lock_cancel_and_abandonment_keep_source_live_and_release_target() {
    let fixture = Fixture::new();
    let mut host = fresh_host();
    approve(&mut host);
    let mut source = fixture.create(&host);
    let mut revision = write(&mut source, &host, "draft:retained", None, FIRST);
    let mut other_host = fresh_host();
    approve(&mut other_host);
    let mut keys = Vec::new();
    for scenario in 0..6 {
        let (target_path, target_key) =
            fixture.copy(&mut source, &host, &format!("cancelled-{scenario}"));
        let candidate = source
            .begin_handoff(
                &host,
                &target_path,
                target_key.key(&fixture.context),
                &|| false,
            )
            .unwrap();
        match scenario {
            0 | 1 => {
                let capability = if scenario == 0 {
                    Capability::StorageRead
                } else {
                    Capability::StorageWrite
                };
                decide(&mut host, capability, Consent::Deny);
                rejected(candidate.commit(&host), "stale_ticket");
            }
            2 => rejected(candidate.commit(&other_host), "storage_wrong_host"),
            3 => {
                host.lock_authorization();
                rejected(candidate.commit(&host), "authorization_locked");
                host.unlock_authorization().unwrap();
                rejected(
                    source.begin_read(&host, "draft:retained"),
                    "plugin_disabled",
                );
                host.enable(PLUGIN).unwrap();
                rejected(
                    source.begin_read(&host, "draft:retained"),
                    "permission_denied",
                );
            }
            4 => candidate.cancel().unwrap(),
            _ => drop(candidate),
        }
        approve(&mut host);
        let mut target = target_owner(&target_path, &target_key, &fixture.context, &host);
        expect_record(&mut target, &host, "draft:retained", revision, FIRST);
        target.close().unwrap();
        drop(target);
        expect_record(&mut source, &host, "draft:retained", revision, FIRST);
        revision = write(&mut source, &host, "draft:retained", Some(revision), FIRST);
        keys.push(target_key);
    }
    source.close().unwrap();
    drop(source);
    let mut reopened = Store::open(
        &fixture.source,
        fixture.source_key.key(&fixture.context),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    expect_record(&mut reopened, &host, "draft:retained", revision, FIRST);
    reopened.close().unwrap();
    drop(reopened);
    fixture.assert_protected(&keys.iter().collect::<Vec<_>>());
}

#[test]
fn admission_refuses_missing_grants_keys_context_and_targets_without_creating_or_replacing_files() {
    let fixture = Fixture::new();
    let mut host = fresh_host();
    decide(&mut host, Capability::StorageWrite, Consent::Allow);
    let mut source = fixture.create(&host);
    let revision = write(&mut source, &host, "draft:retained", None, FIRST);
    let (missing_path, missing_key) = fixture.target("missing");
    rejected(
        source.begin_handoff(
            &host,
            &missing_path,
            missing_key.key(&fixture.context),
            &|| false,
        ),
        "permission_denied",
    );
    assert!(!missing_path.exists());
    decide(&mut host, Capability::StorageRead, Consent::Allow);
    decide(&mut host, Capability::StorageWrite, Consent::Deny);
    rejected(
        source.begin_handoff(
            &host,
            &missing_path,
            missing_key.key(&fixture.context),
            &|| false,
        ),
        "permission_denied",
    );
    assert!(!missing_path.exists());
    approve(&mut host);
    rejected(
        source.begin_handoff(
            &host,
            &missing_path,
            missing_key.key(&fixture.context),
            &|| false,
        ),
        "storage_unavailable",
    );
    assert!(!missing_path.exists());
    assert_eq!(
        fs::read_dir(missing_path.parent().unwrap())
            .unwrap()
            .count(),
        0
    );

    let (target_path, target_key) = fixture.copy(&mut source, &host, "valid");
    let wrong_context = Context::new(
        *fixture.context.store_id(),
        PLUGIN,
        "subject:other",
        fixture.context.limits(),
    )
    .unwrap();
    let wrong_context_key = KeyOwner::new(
        &fixture.directory.0.join("keys"),
        "wrong-context",
        &wrong_context,
    );
    rejected(
        source.begin_handoff(
            &host,
            &target_path,
            wrong_context_key.key(&wrong_context),
            &|| false,
        ),
        "storage_key_context_failed",
    );
    rejected(
        source.begin_handoff(
            &host,
            &target_path,
            missing_key.key(&fixture.context),
            &|| false,
        ),
        "storage_integrity_failed",
    );
    let mut other_host = fresh_host();
    approve(&mut other_host);
    rejected(
        source.begin_handoff(
            &other_host,
            &target_path,
            target_key.key(&fixture.context),
            &|| false,
        ),
        "storage_wrong_host",
    );

    let alias = fixture.directory.0.join("source-alias");
    symlink(fixture.source.parent().unwrap(), &alias).unwrap();
    for path in [
        fixture.source.clone(),
        fixture.source.with_file_name("missing.db"),
        alias.join("records.db"),
    ] {
        rejected(
            source.begin_handoff(&host, &path, target_key.key(&fixture.context), &|| false),
            "storage_invalid_target",
        );
    }
    fs::remove_file(alias).unwrap();
    assert!(!fixture.source.with_file_name("missing.db").exists());
    let mut target = target_owner(&target_path, &target_key, &fixture.context, &host);
    expect_record(&mut target, &host, "draft:retained", revision, FIRST);
    target.close().unwrap();
    drop(target);
    expect_record(&mut source, &host, "draft:retained", revision, FIRST);
    assert_eq!(
        write(&mut source, &host, "draft:retained", Some(revision), NEXT),
        revision + 1
    );
    source.close().unwrap();
    drop(source);
    fixture.assert_protected(&[&missing_key, &target_key, &wrong_context_key]);
}
