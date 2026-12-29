#![cfg(all(feature = "sqlcipher", unix))]

//! Explicit encrypted copies preserve records without adopting old grants.
//! These local journeys do not establish global key retirement or backup policy.

use ekdys_core::{Capability, Consent, Host, Manifest, Permission};
use ekdys_storage::{Context, DataKey, Limits, MAX_RECORD_BYTES, SealedKey, Store};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use zeroize::Zeroizing;

const PLUGIN: &str = "dev.ekdys.record-copy";
const NAMESPACE: &str = "subject:copy-owner";
const ORIGINAL: &[u8] = b"EKDYS_ENCRYPTED_COPY_ORIGINAL_RECORD";
const CURRENT: &[u8] = b"EKDYS_ENCRYPTED_COPY_CURRENT_RECORD";
const REPLACEMENT: &[u8] = b"EKDYS_ENCRYPTED_COPY_NEW_RECORD";
const EPOCH: u64 = 1;
static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("ekdys-record-copy-{}-{id}", std::process::id()));
        create_directory(&path);
        Self(path)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove only the owned copy journey directory");
    }
}

fn create_directory(path: &Path) {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .expect("create private copy journey directory");
}

/// Only the authenticated envelope reaches disk; its root and hash stay with
/// this independent test owner, rather than being learned from either database.
struct KeyOwner {
    root: Zeroizing<[u8; 32]>,
    path: PathBuf,
    hash: [u8; 32],
}

impl KeyOwner {
    fn new(directory: &Path, name: &str, context: &Context) -> Self {
        let mut root = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(root.as_mut()).unwrap();
        let sealed = SealedKey::generate(Zeroizing::new(*root), context, EPOCH).unwrap();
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
            EPOCH,
        )
        .expect("unseal the already retained envelope with its independent expectation")
    }
}

struct Fixture {
    directory: Directory,
    context: Context,
    source: PathBuf,
    source_key: KeyOwner,
}

impl Fixture {
    fn new(records: u32, bytes: u64) -> Self {
        let directory = Directory::new();
        let keys = directory.0.join("keys");
        let source_directory = directory.0.join("source");
        create_directory(&keys);
        create_directory(&source_directory);
        let mut store_id = [0; 16];
        SystemRandom::new().fill(&mut store_id).unwrap();
        let context = Context::new(
            store_id,
            PLUGIN,
            NAMESPACE,
            Limits::new(records, bytes).unwrap(),
        )
        .unwrap();
        let source_key = KeyOwner::new(&keys, "source", &context);
        Self {
            directory,
            context,
            source: source_directory.join("records.db"),
            source_key,
        }
    }

    fn target(&self, name: &str) -> (PathBuf, KeyOwner) {
        let directory = self.directory.0.join(name);
        create_directory(&directory);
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

    fn open(&self, host: &Host) -> Store {
        Store::open(
            &self.source,
            self.source_key.key(&self.context),
            self.context.clone(),
            host,
        )
        .unwrap()
    }

    fn assert_protected(&self, other_keys: &[&KeyOwner]) {
        let mut roots = vec![&self.source_key];
        roots.extend_from_slice(other_keys);
        let mut pending = vec![self.directory.0.clone()];
        while let Some(directory) = pending.pop() {
            assert_eq!(fs::metadata(&directory).unwrap().mode() & 0o777, 0o700);
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let metadata = fs::symlink_metadata(&path).unwrap();
                if metadata.is_dir() {
                    pending.push(path);
                    continue;
                }
                assert!(metadata.is_file(), "copy_unexpected_derived_file_type");
                assert_eq!(metadata.mode() & 0o777, 0o600);
                assert_eq!(metadata.nlink(), 1);
                let contents = fs::read(path).unwrap();
                assert!(!contents.starts_with(b"SQLite format 3\0"));
                for value in [
                    ORIGINAL,
                    CURRENT,
                    REPLACEMENT,
                    PLUGIN.as_bytes(),
                    NAMESPACE.as_bytes(),
                    self.context.store_id().as_slice(),
                    &[0xd7; 128],
                ] {
                    assert!(
                        !contains(&contents, value),
                        "copy_plaintext_visible_on_disk"
                    );
                }
                for key in &roots {
                    let encoded = hexadecimal(key.root.as_ref());
                    assert!(!contains(&contents, key.root.as_ref()));
                    assert!(!contains(&contents, encoded.as_bytes()));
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

fn contains(contents: &[u8], value: &[u8]) -> bool {
    contents.windows(value.len()).any(|part| part == value)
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
                purpose: "Copy synthetic private records to an explicitly selected encrypted store"
                    .into(),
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
    assert!(
        record.value.as_slice() == value,
        "copy_record_value_mismatch"
    );
}

fn expect_incomplete_target(path: &Path, key: &KeyOwner, context: &Context, host: &Host) {
    assert!(path.exists(), "copy_failed_target_must_remain_explicit");
    // A new independent directory owner proves the failed candidate released
    // its lease; a schema failure alone would not prove that owner transition.
    let owner = File::open(path.parent().unwrap()).unwrap();
    owner
        .try_lock()
        .expect("failed target directory lease released");
    drop(owner);
    let error = Store::open(path, key.key(context), context.clone(), host)
        .err()
        .expect("cancelled copy cannot be adopted as a valid partial database");
    assert_ne!(error, "storage_busy");
}

#[test]
fn encrypted_copy_preserves_wal_records_versions_and_quotas_then_requires_fresh_host_grants() {
    let fixture = Fixture::new(3, MAX_RECORD_BYTES as u64 + CURRENT.len() as u64);
    let mut host = fresh_host();
    approve(&mut host);
    let mut source = fixture.create(&host);
    assert_eq!(write(&mut source, &host, "draft:edited", None, ORIGINAL), 1);
    assert_eq!(
        write(&mut source, &host, "draft:edited", Some(1), ORIGINAL),
        2
    );
    assert_eq!(
        write(&mut source, &host, "draft:edited", Some(2), CURRENT),
        3
    );
    assert_eq!(write(&mut source, &host, "draft:empty", None, b""), 4);
    let attachment = Zeroizing::new(vec![0xd7; MAX_RECORD_BYTES]);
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
    let source_database_before = fs::read(&fixture.source).unwrap();
    let source_wal_before = fs::read(fixture.source.with_file_name("records.db-wal")).unwrap();

    let (target_path, target_key) = fixture.target("copied");
    let candidate = source
        .begin_copy(
            &host,
            &target_path,
            target_key.key(&fixture.context),
            &|| false,
        )
        .unwrap();
    fixture.assert_protected(&[&target_key]);
    let mut copied = candidate.commit(&host).unwrap();
    assert!(fs::read(&fixture.source).unwrap() == source_database_before);
    assert!(
        fs::read(fixture.source.with_file_name("records.db-wal")).unwrap() == source_wal_before
    );
    expect_record(&mut source, &host, "draft:edited", 3, CURRENT);
    source.close().unwrap();
    drop(source);
    copied.close().unwrap();
    drop(copied);

    rejected(
        Store::open(
            &fixture.source,
            target_key.key(&fixture.context),
            fixture.context.clone(),
            &host,
        ),
        "storage_integrity_failed",
    );
    rejected(
        Store::open(
            &target_path,
            fixture.source_key.key(&fixture.context),
            fixture.context.clone(),
            &host,
        ),
        "storage_integrity_failed",
    );
    let mut restarted_host = fresh_host();
    let mut restored = Store::open(
        &target_path,
        target_key.key(&fixture.context),
        fixture.context.clone(),
        &restarted_host,
    )
    .unwrap();
    rejected(
        restored.begin_read(&restarted_host, "draft:edited"),
        "permission_denied",
    );
    rejected(
        restored.begin_write(
            &restarted_host,
            "draft:edited",
            Some(3),
            REPLACEMENT,
            ekdys_storage::Compression::Disabled,
        ),
        "permission_denied",
    );
    approve(&mut restarted_host);
    expect_record(&mut restored, &restarted_host, "draft:edited", 3, CURRENT);
    expect_record(&mut restored, &restarted_host, "draft:empty", 4, b"");
    expect_record(
        &mut restored,
        &restarted_host,
        "attachment:chunk",
        5,
        &attachment,
    );
    rejected(
        restored.begin_write(
            &restarted_host,
            "draft:fourth",
            None,
            b"",
            ekdys_storage::Compression::Disabled,
        ),
        "storage_quota_exceeded",
    );
    rejected(
        restored.begin_write(
            &restarted_host,
            "draft:empty",
            Some(4),
            b"x",
            ekdys_storage::Compression::Disabled,
        ),
        "storage_quota_exceeded",
    );
    rejected(
        restored.begin_write(
            &restarted_host,
            "draft:edited",
            Some(2),
            REPLACEMENT,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_revision_conflict",
    );
    assert_eq!(
        write(
            &mut restored,
            &restarted_host,
            "draft:edited",
            Some(3),
            REPLACEMENT
        ),
        4
    );
    restored.close().unwrap();
    drop(restored);
    let mut retained_source = fixture.open(&restarted_host);
    expect_record(
        &mut retained_source,
        &restarted_host,
        "draft:edited",
        3,
        CURRENT,
    );
    expect_record(&mut retained_source, &restarted_host, "draft:empty", 4, b"");
    expect_record(
        &mut retained_source,
        &restarted_host,
        "attachment:chunk",
        5,
        &attachment,
    );
    retained_source.close().unwrap();
    drop(retained_source);
    fixture.assert_protected(&[&target_key]);
}

#[test]
fn read_or_write_revocation_host_lock_and_foreign_commit_reject_copies_then_source_recovers() {
    let fixture = Fixture::new(2, 4096);
    let mut host = fresh_host();
    approve(&mut host);
    let mut source = fixture.create(&host);
    let mut revision = write(&mut source, &host, "draft:retained", None, ORIGINAL);
    let mut other_host = fresh_host();
    approve(&mut other_host);
    let mut retained_keys = Vec::new();
    for scenario in 0..4 {
        let (target_path, target_key) = fixture.target(&format!("revoked-{scenario}"));
        let candidate = source
            .begin_copy(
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
            2 => {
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
            _ => rejected(candidate.commit(&other_host), "storage_wrong_host"),
        }
        approve(&mut host);
        expect_incomplete_target(&target_path, &target_key, &fixture.context, &host);
        expect_record(&mut source, &host, "draft:retained", revision, ORIGINAL);
        revision = write(
            &mut source,
            &host,
            "draft:retained",
            Some(revision),
            ORIGINAL,
        );
        retained_keys.push(target_key);
    }
    source.close().unwrap();
    drop(source);
    let mut reopened = fixture.open(&host);
    expect_record(&mut reopened, &host, "draft:retained", revision, ORIGINAL);
    reopened.close().unwrap();
    drop(reopened);
    fixture.assert_protected(&retained_keys.iter().collect::<Vec<_>>());
}

#[test]
fn explicit_cancel_and_abandoned_copy_release_target_owner_without_retiring_read_only_source() {
    let fixture = Fixture::new(2, 4096);
    let mut host = fresh_host();
    approve(&mut host);
    let mut source = fixture.create(&host);
    let mut revision = write(&mut source, &host, "draft:retained", None, ORIGINAL);
    let mut retained_keys = Vec::new();
    for abandon in [false, true] {
        let name = if abandon { "abandoned" } else { "cancelled" };
        let (target_path, target_key) = fixture.target(name);
        let candidate = source
            .begin_copy(
                &host,
                &target_path,
                target_key.key(&fixture.context),
                &|| false,
            )
            .unwrap();
        fixture.assert_protected(&[&target_key]);
        if abandon {
            drop(candidate);
        } else {
            candidate.cancel().unwrap();
        }
        expect_incomplete_target(&target_path, &target_key, &fixture.context, &host);
        expect_record(&mut source, &host, "draft:retained", revision, ORIGINAL);
        revision = write(
            &mut source,
            &host,
            "draft:retained",
            Some(revision),
            ORIGINAL,
        );
        retained_keys.push(target_key);
    }
    let (target_path, target_key) = fixture.target("explicit-retry");
    let mut copied = source
        .begin_copy(
            &host,
            &target_path,
            target_key.key(&fixture.context),
            &|| false,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    expect_record(&mut copied, &host, "draft:retained", revision, ORIGINAL);
    copied.close().unwrap();
    drop(copied);
    source.close().unwrap();
    drop(source);
    retained_keys.push(target_key);
    fixture.assert_protected(&retained_keys.iter().collect::<Vec<_>>());
}

#[test]
fn missing_permissions_wrong_context_and_occupied_or_aliased_targets_preserve_source_and_target() {
    let fixture = Fixture::new(2, 4096);
    let mut host = fresh_host();
    decide(&mut host, Capability::StorageWrite, Consent::Allow);
    let mut source = fixture.create(&host);
    let revision = write(&mut source, &host, "draft:retained", None, ORIGINAL);
    let (target_path, target_key) = fixture.target("admission");
    rejected(
        source.begin_copy(
            &host,
            &target_path,
            target_key.key(&fixture.context),
            &|| false,
        ),
        "permission_denied",
    );
    assert!(!target_path.exists());
    decide(&mut host, Capability::StorageRead, Consent::Allow);
    decide(&mut host, Capability::StorageWrite, Consent::Deny);
    rejected(
        source.begin_copy(
            &host,
            &target_path,
            target_key.key(&fixture.context),
            &|| false,
        ),
        "permission_denied",
    );
    assert!(!target_path.exists());
    approve(&mut host);
    let mut other_host = fresh_host();
    approve(&mut other_host);
    rejected(
        source.begin_copy(
            &other_host,
            &target_path,
            target_key.key(&fixture.context),
            &|| false,
        ),
        "storage_wrong_host",
    );
    assert!(!target_path.exists());
    let wrong_context = Context::new(
        *fixture.context.store_id(),
        PLUGIN,
        "subject:other",
        fixture.context.limits(),
    )
    .unwrap();
    let wrong_key = KeyOwner::new(
        &fixture.directory.0.join("keys"),
        "wrong-context",
        &wrong_context,
    );
    rejected(
        source.begin_copy(&host, &target_path, wrong_key.key(&wrong_context), &|| {
            false
        }),
        "storage_key_context_failed",
    );
    assert!(!target_path.exists());

    let alias = fixture.directory.0.join("source-alias");
    symlink(fixture.source.parent().unwrap(), &alias).unwrap();
    for same_directory_path in [
        fixture.source.clone(),
        fixture.source.with_file_name("copy.db"),
        alias.join("copy.db"),
    ] {
        rejected(
            source.begin_copy(
                &host,
                &same_directory_path,
                target_key.key(&fixture.context),
                &|| false,
            ),
            "storage_invalid_target",
        );
    }
    fs::remove_file(alias).unwrap();
    assert!(!fixture.source.with_file_name("copy.db").exists());

    let (existing_path, existing_key) = fixture.target("existing");
    let mut existing = Store::create(
        &existing_path,
        existing_key.key(&fixture.context),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        write(&mut existing, &host, "draft:existing", None, CURRENT),
        1
    );
    existing.close().unwrap();
    drop(existing);
    let original_target = fs::read(&existing_path).unwrap();
    rejected(
        source.begin_copy(
            &host,
            &existing_path,
            target_key.key(&fixture.context),
            &|| false,
        ),
        "storage_exists",
    );
    assert!(fs::read(&existing_path).unwrap() == original_target);
    let mut existing = Store::open(
        &existing_path,
        existing_key.key(&fixture.context),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    expect_record(&mut existing, &host, "draft:existing", 1, CURRENT);
    existing.close().unwrap();
    drop(existing);

    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = target_path.with_file_name(format!("records.db{suffix}"));
        let contents = [0xc8; 128];
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&sidecar)
            .unwrap();
        file.write_all(&contents).unwrap();
        file.sync_all().unwrap();
        drop(file);
        rejected(
            source.begin_copy(
                &host,
                &target_path,
                target_key.key(&fixture.context),
                &|| false,
            ),
            "storage_exists",
        );
        assert!(!target_path.exists());
        assert!(fs::read(&sidecar).unwrap() == contents);
        fs::remove_file(sidecar).unwrap();
    }
    fs::set_permissions(target_path.parent().unwrap(), Permissions::from_mode(0o755)).unwrap();
    rejected(
        source.begin_copy(
            &host,
            &target_path,
            target_key.key(&fixture.context),
            &|| false,
        ),
        "storage_permissions",
    );
    fs::set_permissions(target_path.parent().unwrap(), Permissions::from_mode(0o700)).unwrap();
    expect_record(&mut source, &host, "draft:retained", revision, ORIGINAL);
    assert_eq!(
        write(
            &mut source,
            &host,
            "draft:retained",
            Some(revision),
            REPLACEMENT
        ),
        revision + 1
    );
    source.close().unwrap();
    drop(source);
    fixture.assert_protected(&[&target_key, &wrong_key, &existing_key]);
}
