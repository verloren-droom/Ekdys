#![cfg(all(feature = "sqlcipher", unix))]

//! Real encrypted records through current Host decisions and explicit owners.
//! These synthetic journeys do not qualify power loss or external root custody.

use ekdys_core::{Capability, Consent, Host, Manifest, Permission};
use ekdys_storage::{Context, DataKey, Limits, MAX_RECORD_BYTES, SealedKey, Store};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const PLUGIN: &str = "dev.ekdys.records";
const NAMESPACE: &str = "subject:synthetic";
const FIRST: &[u8] = b"EKDYS_PRODUCT_STORAGE_SYNTHETIC_FIRST_RECORD";
const SECOND: &[u8] = b"EKDYS_PRODUCT_STORAGE_SYNTHETIC_SECOND_RECORD";
const REJECTED: &[u8] = b"EKDYS_PRODUCT_STORAGE_SYNTHETIC_REJECTED_CANDIDATE";
const KEY_EPOCH: u64 = 1;
static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("ekdys-product-records-{}-{id}", std::process::id()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .expect("private synthetic record directory");
        Self(path)
    }

    fn database(&self) -> PathBuf {
        self.0.join("records.db")
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove only the owned synthetic record directory");
    }
}

struct Fixture {
    directory: Directory,
    wrapping_root: Zeroizing<[u8; 32]>,
    sealed_key: SealedKey,
    store_id: [u8; 16],
    context: Context,
}

impl Fixture {
    fn new(records: u32, bytes: u64) -> Self {
        let mut wrapping_root = Zeroizing::new([0; 32]);
        let mut store_id = [0; 16];
        SystemRandom::new().fill(wrapping_root.as_mut()).unwrap();
        SystemRandom::new().fill(&mut store_id).unwrap();
        let context = Context::new(
            store_id,
            PLUGIN,
            NAMESPACE,
            Limits::new(records, bytes).unwrap(),
        )
        .unwrap();
        let sealed_key =
            SealedKey::generate(Zeroizing::new(*wrapping_root), &context, KEY_EPOCH).unwrap();
        Self {
            directory: Directory::new(),
            wrapping_root,
            sealed_key,
            store_id,
            context,
        }
    }

    fn key(&self) -> DataKey {
        self.open_key(&self.sealed_key)
    }

    fn open_key(&self, sealed_key: &SealedKey) -> DataKey {
        SealedKey::open(
            sealed_key.as_bytes(),
            &sealed_key.hash(),
            Zeroizing::new(*self.wrapping_root),
            &self.context,
            KEY_EPOCH,
        )
        .unwrap()
    }

    fn other_key(&self) -> DataKey {
        let sealed_key = SealedKey::generate(
            Zeroizing::new(*self.wrapping_root),
            &self.context,
            KEY_EPOCH,
        )
        .unwrap();
        self.open_key(&sealed_key)
    }

    fn create(&self, host: &Host) -> Store {
        Store::create(
            &self.directory.database(),
            self.key(),
            self.context.clone(),
            host,
        )
        .expect("create an explicitly authorized encrypted record store")
    }

    fn open(&self, host: &Host) -> Store {
        Store::open(
            &self.directory.database(),
            self.key(),
            self.context.clone(),
            host,
        )
        .expect("open the same independently selected encrypted store")
    }

    fn assert_encrypted(&self, plaintexts: &[&[u8]]) {
        self.assert_no_plaintext(self.sealed_key.as_bytes(), plaintexts);
        let mut files = 0;
        for entry in fs::read_dir(&self.directory.0).unwrap() {
            let path = entry.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            assert!(metadata.is_file(), "storage_derived_file_type");
            assert_eq!(metadata.mode() & 0o777, 0o600);
            assert_eq!(metadata.nlink(), 1);
            assert!(metadata.len() <= 16 * 1024 * 1024, "storage_file_budget");
            let filename = path.file_name().unwrap().to_str().unwrap();
            assert!(
                matches!(filename, "records.db" | "records.db-wal" | "records.db-shm"),
                "storage_unexpected_derived_file"
            );
            let contents = fs::read(path).unwrap();
            assert!(
                !contents.starts_with(b"SQLite format 3\0"),
                "storage_plaintext_database_header"
            );
            self.assert_no_plaintext(&contents, plaintexts);
            files += 1;
        }
        assert!(files > 0, "storage_database_missing");
    }

    fn assert_no_plaintext(&self, ciphertext: &[u8], plaintexts: &[&[u8]]) {
        let encoded_root = hexadecimal(self.wrapping_root.as_ref());
        for secret in [self.wrapping_root.as_ref(), encoded_root.as_bytes()] {
            assert!(
                !contains(ciphertext, secret),
                "storage_wrapping_root_visible_in_ciphertext"
            );
        }
        for value in plaintexts.iter().copied().chain([
            NAMESPACE.as_bytes(),
            PLUGIN.as_bytes(),
            self.store_id.as_slice(),
        ]) {
            assert!(
                !contains(ciphertext, value),
                "storage_record_or_context_visible_in_ciphertext"
            );
        }
        // The fixture has no raw DEK access. Its wrapping-root and plaintext
        // checks do not claim to inspect the inaccessible DEK or native copies.
    }
}

fn hexadecimal(bytes: &[u8]) -> Zeroizing<String> {
    let mut value = Zeroizing::new(String::with_capacity(bytes.len() * 2));
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        value.push(char::from(DIGITS[usize::from(byte >> 4)]));
        value.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    value
}

fn contains(contents: &[u8], expected: &[u8]) -> bool {
    contents
        .windows(expected.len())
        .any(|part| part == expected)
}

fn manifest(plugin: &str) -> Manifest {
    Manifest {
        format_version: 1,
        description: None,
        repository: None,
        name: plugin.into(),
        version: "0.1.1".into(),
        author: None,
        api_version: 1,
        target: "server".into(),
        main: ekdys_core::PluginEntry::JavaScript,
        dependencies: Vec::new(),
        contributions: Vec::new(),
        resources: Vec::new(),
        resource_packs: None,
        permissions: [
            Capability::RecordRead,
            Capability::RecordWrite,
            Capability::StorageRead,
            Capability::StorageWrite,
        ]
        .into_iter()
        .map(|capability| Permission {
            capability,
            scope: "self".into(),
            purpose: "Use synthetic private records through the controlled storage boundary".into(),
            required: false,
        })
        .collect(),
    }
}

fn fresh_host() -> Host {
    let mut host = Host::new().unwrap();
    host.install(manifest(PLUGIN)).unwrap();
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

fn write(store: &mut Store, host: &Host, id: &str, expected: Option<u64>, value: &[u8]) -> u64 {
    store
        .begin_write(
            host,
            id,
            expected,
            value,
            ekdys_storage::Compression::Disabled,
        )
        .unwrap()
        .commit(host)
        .unwrap()
}

fn expect_record(store: &mut Store, host: &Host, id: &str, revision: u64, expected: &[u8]) {
    let record = store
        .begin_read(host, id)
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, revision);
    assert!(
        record.value.as_slice() == expected,
        "storage_record_value_mismatch"
    );
}

#[test]
fn explicit_creation_and_reopening_keep_records_versions_and_fresh_host_permissions_separate() {
    let fixture = Fixture::new(4, 4 * MAX_RECORD_BYTES as u64);
    let path = fixture.directory.database();
    let mut host = fresh_host();
    rejected(
        Store::create(&path, fixture.key(), fixture.context.clone(), &host),
        "permission_denied",
    );
    assert!(!path.exists());
    // Permissions for memory records cannot grant persistent-record access.
    decide(&mut host, Capability::RecordRead, Consent::Allow);
    decide(&mut host, Capability::RecordWrite, Consent::Allow);
    rejected(
        Store::create(&path, fixture.key(), fixture.context.clone(), &host),
        "permission_denied",
    );
    assert!(!path.exists());
    decide(&mut host, Capability::StorageWrite, Consent::Allow);
    let mut store = fixture.create(&host);
    rejected(store.begin_read(&host, "draft:first"), "permission_denied");
    let first_revision = write(&mut store, &host, "draft:first", None, FIRST);
    let second_revision = write(&mut store, &host, "draft:second", None, SECOND);
    assert_eq!((first_revision, second_revision), (1, 2));
    decide(&mut host, Capability::StorageRead, Consent::Allow);
    expect_record(&mut store, &host, "draft:first", first_revision, FIRST);
    expect_record(&mut store, &host, "draft:second", second_revision, SECOND);
    assert!(
        store
            .begin_read(&host, "draft:absent")
            .unwrap()
            .finish(&host)
            .unwrap()
            .is_none()
    );
    let updated = write(
        &mut store,
        &host,
        "draft:first",
        Some(first_revision),
        SECOND,
    );
    assert_eq!(updated, first_revision + 1);
    expect_record(&mut store, &host, "draft:first", updated, SECOND);
    let attachment = Zeroizing::new(vec![0xd4; MAX_RECORD_BYTES]);
    let attachment_revision = write(&mut store, &host, "attachment:chunk", None, &attachment);
    expect_record(
        &mut store,
        &host,
        "attachment:chunk",
        attachment_revision,
        &attachment,
    );
    fixture.assert_encrypted(&[FIRST, SECOND]);
    store.close().unwrap();
    drop(store);

    let mut restarted_host = fresh_host();
    let mut reopened = fixture.open(&restarted_host);
    rejected(
        reopened.begin_read(&restarted_host, "draft:first"),
        "permission_denied",
    );
    rejected(
        reopened.begin_write(
            &restarted_host,
            "draft:first",
            Some(updated),
            REJECTED,
            ekdys_storage::Compression::Disabled,
        ),
        "permission_denied",
    );
    approve(&mut restarted_host);
    expect_record(
        &mut reopened,
        &restarted_host,
        "draft:first",
        updated,
        SECOND,
    );
    expect_record(
        &mut reopened,
        &restarted_host,
        "draft:second",
        second_revision,
        SECOND,
    );
    expect_record(
        &mut reopened,
        &restarted_host,
        "attachment:chunk",
        attachment_revision,
        &attachment,
    );
    let next = write(
        &mut reopened,
        &restarted_host,
        "draft:first",
        Some(updated),
        FIRST,
    );
    assert_eq!(next, updated + 1);
    reopened.close().unwrap();
    drop(reopened);
    fixture.assert_encrypted(&[FIRST, SECOND, REJECTED]);
}

#[test]
fn revoked_disabled_reinstalled_and_foreign_host_candidates_cannot_deliver_or_commit_old_work() {
    let fixture = Fixture::new(4, 4096);
    let mut host = fresh_host();
    approve(&mut host);
    let mut store = fixture.create(&host);
    let mut revision = write(&mut store, &host, "draft:active", None, FIRST);

    let reading = store.begin_read(&host, "draft:active").unwrap();
    decide(&mut host, Capability::StorageRead, Consent::Deny);
    rejected(reading.finish(&host), "stale_ticket");
    rejected(store.begin_read(&host, "draft:active"), "permission_denied");
    decide(&mut host, Capability::StorageRead, Consent::Allow);
    expect_record(&mut store, &host, "draft:active", revision, FIRST);

    // Even the absence of a record is delivered only under the original
    // operation's current authorization, rather than becoming a side channel.
    let absence = store.begin_read(&host, "draft:absent").unwrap();
    decide(&mut host, Capability::StorageRead, Consent::Deny);
    rejected(absence.finish(&host), "stale_ticket");
    decide(&mut host, Capability::StorageRead, Consent::Allow);

    let writing = store
        .begin_write(
            &host,
            "draft:active",
            Some(revision),
            REJECTED,
            ekdys_storage::Compression::Disabled,
        )
        .unwrap();
    decide(&mut host, Capability::StorageWrite, Consent::Deny);
    decide(&mut host, Capability::StorageWrite, Consent::Allow);
    rejected(writing.commit(&host), "stale_ticket");
    expect_record(&mut store, &host, "draft:active", revision, FIRST);

    for reinstall in [false, true] {
        let reading = store.begin_read(&host, "draft:active").unwrap();
        if reinstall {
            host.uninstall(PLUGIN).unwrap();
            host.install(manifest(PLUGIN)).unwrap();
            host.enable(PLUGIN).unwrap();
            approve(&mut host);
        } else {
            host.disable(PLUGIN).unwrap();
            host.enable(PLUGIN).unwrap();
        }
        rejected(reading.finish(&host), "stale_ticket");
        let writing = store
            .begin_write(
                &host,
                "draft:active",
                Some(revision),
                REJECTED,
                ekdys_storage::Compression::Disabled,
            )
            .unwrap();
        if reinstall {
            host.uninstall(PLUGIN).unwrap();
            host.install(manifest(PLUGIN)).unwrap();
            host.enable(PLUGIN).unwrap();
            approve(&mut host);
        } else {
            host.disable(PLUGIN).unwrap();
            host.enable(PLUGIN).unwrap();
        }
        rejected(writing.commit(&host), "stale_ticket");
        expect_record(&mut store, &host, "draft:active", revision, FIRST);
        let next = write(&mut store, &host, "draft:active", Some(revision), FIRST);
        assert_eq!(next, revision + 1);
        revision = next;
    }

    let mut other = fresh_host();
    approve(&mut other);
    rejected(
        store.begin_read(&other, "draft:active"),
        "storage_wrong_host",
    );
    let reading = store.begin_read(&host, "draft:active").unwrap();
    rejected(reading.finish(&other), "storage_wrong_host");
    let writing = store
        .begin_write(
            &host,
            "draft:active",
            Some(revision),
            REJECTED,
            ekdys_storage::Compression::Disabled,
        )
        .unwrap();
    rejected(writing.commit(&other), "storage_wrong_host");
    expect_record(&mut store, &host, "draft:active", revision, FIRST);
    assert_eq!(
        write(&mut store, &host, "draft:active", Some(revision), SECOND),
        revision + 1
    );
    store.close().unwrap();
    drop(store);
    fixture.assert_encrypted(&[FIRST, SECOND, REJECTED]);
}

#[test]
fn logical_quotas_and_compare_exchange_reject_candidates_then_abandonment_requires_explicit_reopen()
{
    let fixture = Fixture::new(2, 128);
    let mut host = fresh_host();
    approve(&mut host);
    let mut store = fixture.create(&host);
    let first = write(&mut store, &host, "draft:first", None, FIRST);
    let second = write(&mut store, &host, "draft:second", None, SECOND);
    rejected(
        store.begin_write(
            &host,
            "draft:third",
            None,
            b"third",
            ekdys_storage::Compression::Disabled,
        ),
        "storage_quota_exceeded",
    );
    rejected(
        store.begin_write(
            &host,
            "draft:first",
            None,
            REJECTED,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_revision_conflict",
    );
    rejected(
        store.begin_write(
            &host,
            "draft:first",
            Some(first + 1),
            REJECTED,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_revision_conflict",
    );
    rejected(
        store.begin_write(
            &host,
            "draft:absent",
            Some(1),
            REJECTED,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_revision_conflict",
    );
    let over_quota = Zeroizing::new(vec![0xc6; 128]);
    rejected(
        store.begin_write(
            &host,
            "draft:first",
            Some(first),
            &over_quota,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_quota_exceeded",
    );
    let oversized = Zeroizing::new(vec![0xc7; MAX_RECORD_BYTES + 1]);
    rejected(
        store.begin_write(
            &host,
            "draft:first",
            Some(first),
            &oversized,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_invalid_input",
    );
    rejected(
        store.begin_write(
            &host,
            "../outside",
            None,
            b"invalid",
            ekdys_storage::Compression::Disabled,
        ),
        "storage_invalid_input",
    );
    expect_record(&mut store, &host, "draft:first", first, FIRST);
    expect_record(&mut store, &host, "draft:second", second, SECOND);
    store
        .begin_write(
            &host,
            "draft:first",
            Some(first),
            REJECTED,
            ekdys_storage::Compression::Disabled,
        )
        .unwrap()
        .cancel()
        .unwrap();
    expect_record(&mut store, &host, "draft:first", first, FIRST);

    // This candidate really updates the encrypted database transaction before
    // it is abandoned. Drop is a fallback, never a confirmed successful cancel.
    drop(
        store
            .begin_write(
                &host,
                "draft:first",
                Some(first),
                REJECTED,
                ekdys_storage::Compression::Disabled,
            )
            .unwrap(),
    );
    rejected(
        store.begin_read(&host, "draft:first"),
        "storage_unavailable",
    );
    rejected(
        store.begin_write(
            &host,
            "draft:first",
            Some(first),
            SECOND,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_unavailable",
    );
    rejected(store.lock(), "storage_unavailable");
    rejected(store.unlock(fixture.key(), &host), "storage_unavailable");
    rejected(
        store.begin_read(&host, "draft:first"),
        "storage_unavailable",
    );
    store.close().unwrap();
    drop(store);
    let mut reopened = fixture.open(&host);
    expect_record(&mut reopened, &host, "draft:first", first, FIRST);
    expect_record(&mut reopened, &host, "draft:second", second, SECOND);
    // A smaller replacement returns logical quota in the same transaction.
    let shorter = write(&mut reopened, &host, "draft:first", Some(first), b"");
    assert_eq!(shorter, first + 1);
    assert_eq!(
        write(&mut reopened, &host, "draft:second", Some(second), REJECTED),
        second + 1
    );
    reopened.close().unwrap();
    drop(reopened);
    fixture.assert_encrypted(&[FIRST, SECOND, REJECTED]);
}

fn unchanged_file(path: &Path, before: &[u8]) {
    assert!(
        fs::read(path).unwrap() == before,
        "storage_refusal_changed_database"
    );
}

#[test]
fn wrong_material_and_context_never_initialize_or_replace_an_existing_database() {
    let fixture = Fixture::new(4, 4096);
    let path = fixture.directory.database();
    let mut host = fresh_host();
    approve(&mut host);
    let mut store = fixture.create(&host);
    let revision = write(&mut store, &host, "draft:retained", None, FIRST);
    store.close().unwrap();
    drop(store);
    let original = fs::read(&path).unwrap();
    rejected(
        Store::open(&path, fixture.other_key(), fixture.context.clone(), &host),
        "storage_integrity_failed",
    );
    unchanged_file(&path, &original);
    let mut other_id = fixture.store_id;
    other_id[0] ^= 1;
    let mut other_host = fresh_host();
    other_host
        .install(manifest("dev.ekdys.other-records"))
        .unwrap();
    for wrong in [
        Context::new(other_id, PLUGIN, NAMESPACE, Limits::new(4, 4096).unwrap()).unwrap(),
        Context::new(
            fixture.store_id,
            PLUGIN,
            "subject:other",
            Limits::new(4, 4096).unwrap(),
        )
        .unwrap(),
        Context::new(
            fixture.store_id,
            "dev.ekdys.other-records",
            NAMESPACE,
            Limits::new(4, 4096).unwrap(),
        )
        .unwrap(),
        Context::new(
            fixture.store_id,
            PLUGIN,
            NAMESPACE,
            Limits::new(3, 4096).unwrap(),
        )
        .unwrap(),
        Context::new(
            fixture.store_id,
            PLUGIN,
            NAMESPACE,
            Limits::new(4, 2048).unwrap(),
        )
        .unwrap(),
    ] {
        rejected(
            Store::open(&path, fixture.key(), wrong, &other_host),
            "storage_key_context_failed",
        );
        unchanged_file(&path, &original);
    }
    // Explicit create and open have separate authority: neither path adopts
    // an existing file or invents an empty store after a material failure.
    rejected(
        Store::create(&path, fixture.key(), fixture.context.clone(), &host),
        "storage_exists",
    );
    unchanged_file(&path, &original);
    let missing = fixture.directory.0.join("missing.db");
    rejected(
        Store::open(&missing, fixture.key(), fixture.context.clone(), &host),
        "storage_unavailable",
    );
    assert!(!missing.exists());
    let malformed = fixture.directory.0.join("malformed.db");
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&malformed)
        .unwrap();
    assert!(Store::open(&malformed, fixture.key(), fixture.context.clone(), &host).is_err());
    assert_eq!(fs::metadata(&malformed).unwrap().len(), 0);
    fs::remove_file(malformed).unwrap();
    let mut reopened = fixture.open(&host);
    expect_record(&mut reopened, &host, "draft:retained", revision, FIRST);
    assert_eq!(
        write(
            &mut reopened,
            &host,
            "draft:retained",
            Some(revision),
            SECOND
        ),
        revision + 1
    );
    reopened.close().unwrap();
    drop(reopened);
    fixture.assert_encrypted(&[FIRST, SECOND]);
}

#[test]
fn private_directory_lease_and_file_checks_refuse_competing_or_unsafe_owners_then_recover() {
    let fixture = Fixture::new(4, 4096);
    let path = fixture.directory.database();
    let mut host = fresh_host();
    approve(&mut host);
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let sidecar = PathBuf::from(name);
        fs::write(&sidecar, b"synthetic retained sidecar").unwrap();
        fs::set_permissions(&sidecar, Permissions::from_mode(0o600)).unwrap();
        rejected(
            Store::create(&path, fixture.key(), fixture.context.clone(), &host),
            "storage_exists",
        );
        assert!(!path.exists());
        assert!(fs::read(&sidecar).unwrap() == b"synthetic retained sidecar");
        // The fixture explicitly resolves this orphan. The adapter never
        // deletes it or adopts it as part of a new database.
        fs::remove_file(sidecar).unwrap();
    }
    let mut store = fixture.create(&host);
    let revision = write(&mut store, &host, "draft:retained", None, FIRST);
    rejected(
        Store::open(&path, fixture.key(), fixture.context.clone(), &host),
        "storage_busy",
    );
    store.close().unwrap();
    drop(store);
    let original = fs::read(&path).unwrap();
    let directory_owner = File::open(&fixture.directory.0).unwrap();
    directory_owner.try_lock().unwrap();
    rejected(
        Store::open(&path, fixture.key(), fixture.context.clone(), &host),
        "storage_busy",
    );
    drop(directory_owner);
    unchanged_file(&path, &original);

    fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
    rejected(
        Store::open(&path, fixture.key(), fixture.context.clone(), &host),
        "storage_permissions",
    );
    fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
    let linked = fixture.directory.0.join("linked.db");
    fs::hard_link(&path, &linked).unwrap();
    rejected(
        Store::open(&path, fixture.key(), fixture.context.clone(), &host),
        "storage_invalid_target",
    );
    fs::remove_file(linked).unwrap();
    let alias = fixture.directory.0.join("alias.db");
    symlink(&path, &alias).unwrap();
    rejected(
        Store::open(&alias, fixture.key(), fixture.context.clone(), &host),
        "storage_invalid_target",
    );
    fs::remove_file(alias).unwrap();
    fs::set_permissions(&fixture.directory.0, Permissions::from_mode(0o755)).unwrap();
    rejected(
        Store::open(&path, fixture.key(), fixture.context.clone(), &host),
        "storage_permissions",
    );
    fs::set_permissions(&fixture.directory.0, Permissions::from_mode(0o700)).unwrap();
    unchanged_file(&path, &original);
    let mut reopened = fixture.open(&host);
    expect_record(&mut reopened, &host, "draft:retained", revision, FIRST);
    assert_eq!(
        write(
            &mut reopened,
            &host,
            "draft:retained",
            Some(revision),
            SECOND
        ),
        revision + 1
    );
    reopened.close().unwrap();
    drop(reopened);
    fixture.assert_encrypted(&[FIRST, SECOND]);
}

fn percentile_microseconds(sorted: &[Duration], percentile: usize) -> f64 {
    let rank = (sorted.len() * percentile).div_ceil(100);
    sorted[rank.saturating_sub(1)].as_secs_f64() * 1_000_000.0
}

// Read the current test thread, so a wall-clock pause can be distinguished
// from work done by this thread. Unsupported Unix targets report no sample.
fn thread_cpu_time() -> Option<Duration> {
    #[cfg(any(
        target_vendor = "apple",
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    {
        use nix::time::{ClockId, clock_gettime};
        let time = clock_gettime(ClockId::CLOCK_THREAD_CPUTIME_ID)
            .expect("storage_thread_cpu_clock_unavailable");
        Some(Duration::new(
            time.tv_sec().try_into().unwrap(),
            time.tv_nsec().try_into().unwrap(),
        ))
    }
    #[cfg(not(any(
        target_vendor = "apple",
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    )))]
    {
        None
    }
}

fn cpu_elapsed(start: Option<Duration>, end: Option<Duration>) -> Option<Duration> {
    start.zip(end).map(|(start, end)| {
        end.checked_sub(start)
            .expect("storage_thread_cpu_clock_reversed")
    })
}

#[test]
fn sustained_full_records_keep_wal_bounded_and_reopen_with_fresh_authorization() {
    struct WriteObservation {
        update: usize,
        prepare: Duration,
        commit: Duration,
        total: Duration,
        prepare_cpu: Option<Duration>,
        commit_cpu: Option<Duration>,
        wal_before: u64,
        wal_after: u64,
    }

    const UPDATES: usize = 320;
    const WAL_OBSERVATION_BUDGET: u64 = 16 * 1024 * 1024;
    let fixture = Fixture::new(2, 2 * MAX_RECORD_BYTES as u64);
    let mut host = fresh_host();
    approve(&mut host);
    let started = Instant::now();
    let mut store = fixture.create(&host);
    let create_elapsed = started.elapsed();
    let ids = ["attachment:first", "attachment:second"];
    let mut payloads = [
        Zeroizing::new(vec![0xd4; MAX_RECORD_BYTES]),
        Zeroizing::new(vec![0xd5; MAX_RECORD_BYTES]),
    ];
    let mut revisions = [
        write(&mut store, &host, ids[0], None, &payloads[0]),
        write(&mut store, &host, ids[1], None, &payloads[1]),
    ];
    let wal = fixture.directory.0.join("records.db-wal");
    // A read-only FD holds no SQLite read transaction or SHM lock. Compare
    // generations outside the operation timers; never output the header.
    let wal_observer = File::open(&wal).unwrap();
    let mut previous_header = [0; 32];
    wal_observer.read_exact_at(&mut previous_header, 0).unwrap();
    let mut previous_wal_bytes = fs::metadata(&wal).unwrap().len();
    let mut peak_wal_bytes = previous_wal_bytes;
    let mut observed_wal_reductions = 0usize;
    let mut observed_wal_restarts = 0usize;
    let mut write_samples = Vec::with_capacity(UPDATES);
    let mut read_samples = Vec::with_capacity(UPDATES);
    let mut observations = Vec::with_capacity(UPDATES);

    let sustained_started = Instant::now();
    for update in 0..UPDATES {
        let selected = update % ids.len();
        // Data preparation is outside the write sample. Each actual database
        // operation still processes a full legal 64KiB record under FULL sync.
        payloads[selected].fill((update % 251 + 1) as u8);
        payloads[selected][..8].copy_from_slice(&(update as u64).to_be_bytes());
        let cpu_started = thread_cpu_time();
        let started = Instant::now();
        let pending = store
            .begin_write(
                &host,
                ids[selected],
                Some(revisions[selected]),
                &payloads[selected],
                ekdys_storage::Compression::Disabled,
            )
            .unwrap();
        let prepare = started.elapsed();
        let cpu_prepared = thread_cpu_time();
        let revision = pending.commit(&host).unwrap();
        let total = started.elapsed();
        let cpu_committed = thread_cpu_time();
        write_samples.push(total);
        assert_eq!(revision, revisions[selected] + 1);
        revisions[selected] = revision;
        let started = Instant::now();
        expect_record(
            &mut store,
            &host,
            ids[selected],
            revision,
            &payloads[selected],
        );
        read_samples.push(started.elapsed());
        let wal_bytes = fs::metadata(&wal).unwrap().len();
        let mut header = [0; 32];
        wal_observer.read_exact_at(&mut header, 0).unwrap();
        observed_wal_restarts += usize::from(header[16..24] != previous_header[16..24]);
        previous_header = header;
        observations.push(WriteObservation {
            update,
            prepare,
            commit: total - prepare,
            total,
            prepare_cpu: cpu_elapsed(cpu_started, cpu_prepared),
            commit_cpu: cpu_elapsed(cpu_prepared, cpu_committed),
            wal_before: previous_wal_bytes,
            wal_after: wal_bytes,
        });
        peak_wal_bytes = peak_wal_bytes.max(wal_bytes);
        observed_wal_reductions += usize::from(wal_bytes < previous_wal_bytes);
        previous_wal_bytes = wal_bytes;
        assert!(
            wal_bytes <= WAL_OBSERVATION_BUDGET,
            "storage_sustained_wal_observation_budget"
        );
    }
    let sustained_elapsed = sustained_started.elapsed();
    assert!(
        observed_wal_restarts > 0,
        "storage_sustained_wal_maintenance_not_observed"
    );
    drop(wal_observer);
    let started = Instant::now();
    store.close().unwrap();
    drop(store);
    let close_elapsed = started.elapsed();
    fixture.assert_encrypted(&[payloads[0].as_slice(), payloads[1].as_slice()]);

    let mut restarted_host = fresh_host();
    let started = Instant::now();
    let mut reopened = fixture.open(&restarted_host);
    let reopen_elapsed = started.elapsed();
    rejected(
        reopened.begin_read(&restarted_host, ids[0]),
        "permission_denied",
    );
    rejected(
        reopened.begin_write(
            &restarted_host,
            ids[0],
            Some(revisions[0]),
            FIRST,
            ekdys_storage::Compression::Disabled,
        ),
        "permission_denied",
    );
    approve(&mut restarted_host);
    for selected in 0..ids.len() {
        expect_record(
            &mut reopened,
            &restarted_host,
            ids[selected],
            revisions[selected],
            &payloads[selected],
        );
    }
    let next = write(
        &mut reopened,
        &restarted_host,
        ids[0],
        Some(revisions[0]),
        FIRST,
    );
    assert_eq!(next, revisions[0] + 1);
    expect_record(&mut reopened, &restarted_host, ids[0], next, FIRST);
    let started = Instant::now();
    reopened.close().unwrap();
    drop(reopened);
    let reopened_close_elapsed = started.elapsed();
    fixture.assert_encrypted(&[FIRST, payloads[1].as_slice()]);

    write_samples.sort_unstable();
    read_samples.sort_unstable();
    // This finite debug-build observation carries no machine-independent
    // latency target, physical quota guarantee, or production capacity claim.
    println!(
        "storage_sustained_summary updates={} record_bytes={} write_p50_us={:.3} write_p95_us={:.3} write_p99_us={:.3} write_max_us={:.3} read_p50_us={:.3} read_p95_us={:.3} read_p99_us={:.3} read_max_us={:.3} wal_peak_bytes={} wal_reductions={} wal_restarts={} elapsed_ms={:.3} create_ms={:.3} close_ms={:.3} reopen_ms={:.3} reopened_close_ms={:.3}",
        UPDATES,
        MAX_RECORD_BYTES,
        percentile_microseconds(&write_samples, 50),
        percentile_microseconds(&write_samples, 95),
        percentile_microseconds(&write_samples, 99),
        write_samples.last().unwrap().as_secs_f64() * 1_000_000.0,
        percentile_microseconds(&read_samples, 50),
        percentile_microseconds(&read_samples, 95),
        percentile_microseconds(&read_samples, 99),
        read_samples.last().unwrap().as_secs_f64() * 1_000_000.0,
        peak_wal_bytes,
        observed_wal_reductions,
        observed_wal_restarts,
        sustained_elapsed.as_secs_f64() * 1_000.0,
        create_elapsed.as_secs_f64() * 1_000.0,
        close_elapsed.as_secs_f64() * 1_000.0,
        reopen_elapsed.as_secs_f64() * 1_000.0,
        reopened_close_elapsed.as_secs_f64() * 1_000.0,
    );
    let slowest = observations
        .iter()
        .max_by_key(|sample| sample.total)
        .unwrap();
    // Wall-clock phase attribution and WAL-size correlation only. Preparation
    // includes maintenance, authorization and SQL; commit includes final
    // authorization and native COMMIT. Neither phase identifies CPU/IO cause.
    println!(
        "storage_write_tail update={} prepare_us={:.3} commit_us={:.3} total_us={:.3} wal_before_bytes={} wal_after_bytes={}",
        slowest.update,
        slowest.prepare.as_secs_f64() * 1_000_000.0,
        slowest.commit.as_secs_f64() * 1_000_000.0,
        slowest.total.as_secs_f64() * 1_000_000.0,
        slowest.wal_before,
        slowest.wal_after,
    );
    for sample in observations.iter().filter(|sample| {
        sample.total >= Duration::from_millis(20) || sample.update == slowest.update
    }) {
        // CPU intervals include the two clock reads at the phase boundary;
        // they cannot by themselves distinguish IO wait from descheduling.
        println!(
            "storage_write_cpu update={} cpu_available={} prepare_wall_us={:.3} prepare_cpu_us={:.3} commit_wall_us={:.3} commit_cpu_us={:.3}",
            sample.update,
            usize::from(sample.prepare_cpu.is_some() && sample.commit_cpu.is_some()),
            sample.prepare.as_secs_f64() * 1_000_000.0,
            sample.prepare_cpu.unwrap_or_default().as_secs_f64() * 1_000_000.0,
            sample.commit.as_secs_f64() * 1_000_000.0,
            sample.commit_cpu.unwrap_or_default().as_secs_f64() * 1_000_000.0,
        );
    }
}

#[test]
fn host_lock_rejects_pending_work_and_store_unlock_never_restores_revoked_permissions() {
    let fixture = Fixture::new(4, 4096);
    let path = fixture.directory.database();
    let mut host = fresh_host();
    approve(&mut host);
    let mut store = fixture.create(&host);
    let revision = write(&mut store, &host, "draft:locked", None, FIRST);
    rejected(store.unlock(fixture.key(), &host), "storage_not_locked");

    let reading = store.begin_read(&host, "draft:locked").unwrap();
    host.lock_authorization();
    rejected(reading.finish(&host), "authorization_locked");
    host.unlock_authorization().unwrap();
    host.enable(PLUGIN).unwrap();
    approve(&mut host);
    expect_record(&mut store, &host, "draft:locked", revision, FIRST);
    let writing = store
        .begin_write(
            &host,
            "draft:locked",
            Some(revision),
            REJECTED,
            ekdys_storage::Compression::Disabled,
        )
        .unwrap();
    host.lock_authorization();
    rejected(writing.commit(&host), "authorization_locked");

    // The pending candidate's exclusive borrow has now ended. Closing this
    // native connection does not release the original directory owner.
    store.lock().unwrap();
    store.lock().unwrap();
    rejected(store.begin_read(&host, "draft:locked"), "storage_locked");
    rejected(
        store.begin_write(
            &host,
            "draft:locked",
            Some(revision),
            SECOND,
            ekdys_storage::Compression::Disabled,
        ),
        "storage_locked",
    );
    let competing_host = fresh_host();
    rejected(
        Store::open(
            &path,
            fixture.key(),
            fixture.context.clone(),
            &competing_host,
        ),
        "storage_busy",
    );
    // A locked Host is refused before any filesystem access or lease attempt.
    rejected(
        Store::open(&path, fixture.key(), fixture.context.clone(), &host),
        "authorization_locked",
    );
    rejected(store.unlock(fixture.key(), &host), "authorization_locked");
    host.unlock_authorization().unwrap();
    // Obtaining the data key does not enable the plugin or recreate grants.
    store.unlock(fixture.key(), &host).unwrap();
    rejected(store.begin_read(&host, "draft:locked"), "plugin_disabled");
    rejected(
        store.begin_write(
            &host,
            "draft:locked",
            Some(revision),
            SECOND,
            ekdys_storage::Compression::Disabled,
        ),
        "plugin_disabled",
    );
    host.enable(PLUGIN).unwrap();
    rejected(store.begin_read(&host, "draft:locked"), "permission_denied");
    rejected(
        store.begin_write(
            &host,
            "draft:locked",
            Some(revision),
            SECOND,
            ekdys_storage::Compression::Disabled,
        ),
        "permission_denied",
    );
    approve(&mut host);
    expect_record(&mut store, &host, "draft:locked", revision, FIRST);
    assert_eq!(
        write(&mut store, &host, "draft:locked", Some(revision), SECOND),
        revision + 1
    );

    store.lock().unwrap();
    rejected(
        Store::open(&path, fixture.key(), fixture.context.clone(), &host),
        "storage_busy",
    );
    store.close().unwrap();
    drop(store);
    let mut reopened = fixture.open(&host);
    expect_record(&mut reopened, &host, "draft:locked", revision + 1, SECOND);
    reopened.close().unwrap();
    drop(reopened);
    fixture.assert_encrypted(&[FIRST, SECOND, REJECTED]);
}

fn replace_owned_database_bytes(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}

#[test]
fn locked_store_requires_new_key_and_authenticated_cold_file_before_it_can_resume() {
    let fixture = Fixture::new(4, 4096);
    let mut host = fresh_host();
    approve(&mut host);
    let mut store = fixture.create(&host);
    let revision = write(&mut store, &host, "draft:cold", None, FIRST);
    let mut other_host = fresh_host();
    approve(&mut other_host);
    // Wrong-host priority does not reveal whether the original store is ready.
    rejected(
        store.unlock(fixture.key(), &other_host),
        "storage_wrong_host",
    );
    store.lock().unwrap();
    rejected(
        store.unlock(fixture.other_key(), &host),
        "storage_integrity_failed",
    );
    rejected(store.begin_read(&host, "draft:cold"), "storage_locked");
    rejected(
        store.unlock(fixture.key(), &other_host),
        "storage_wrong_host",
    );

    let path = fixture.directory.database();
    let identity = (
        fs::metadata(&path).unwrap().dev(),
        fs::metadata(&path).unwrap().ino(),
    );
    let original = fs::read(&path).unwrap();
    assert!(original.len() > 64, "storage_cold_database_too_short");
    let mut damaged = original.clone();
    // The fixture changes authenticated page ciphertext in the same closed
    // file, without replacing the inode or touching the store's context.
    damaged[64] ^= 1;
    replace_owned_database_bytes(&path, &damaged);
    assert_eq!(
        (
            fs::metadata(&path).unwrap().dev(),
            fs::metadata(&path).unwrap().ino()
        ),
        identity
    );
    rejected(
        store.unlock(fixture.key(), &host),
        "storage_integrity_failed",
    );
    rejected(store.begin_read(&host, "draft:cold"), "storage_locked");
    replace_owned_database_bytes(&path, &original);
    assert_eq!(
        (
            fs::metadata(&path).unwrap().dev(),
            fs::metadata(&path).unwrap().ino()
        ),
        identity
    );
    store.unlock(fixture.key(), &host).unwrap();
    expect_record(&mut store, &host, "draft:cold", revision, FIRST);
    assert_eq!(
        write(&mut store, &host, "draft:cold", Some(revision), SECOND),
        revision + 1
    );
    store.close().unwrap();
    drop(store);
    fixture.assert_encrypted(&[FIRST, SECOND]);
    // A successful native close and authenticated cold reopen are observable.
    // This does not inspect or prove zeroization of every process/OS key copy.
}

#[test]
fn repeated_store_lock_and_cold_unlock_keep_data_and_owner_stable() {
    const CYCLES: usize = 32;
    let fixture = Fixture::new(2, 4096);
    let mut host = fresh_host();
    approve(&mut host);
    let mut store = fixture.create(&host);
    let revision = write(&mut store, &host, "draft:cycles", None, FIRST);
    let mut lock_samples = Vec::with_capacity(CYCLES);
    let mut unlock_samples = Vec::with_capacity(CYCLES);
    for _ in 0..CYCLES {
        let started = Instant::now();
        store.lock().unwrap();
        lock_samples.push(started.elapsed());
        rejected(store.begin_read(&host, "draft:cycles"), "storage_locked");
        let started = Instant::now();
        store.unlock(fixture.key(), &host).unwrap();
        unlock_samples.push(started.elapsed());
        expect_record(&mut store, &host, "draft:cycles", revision, FIRST);
    }
    assert_eq!(
        write(&mut store, &host, "draft:cycles", Some(revision), SECOND),
        revision + 1
    );
    store.lock().unwrap();
    store.close().unwrap();
    drop(store);
    let mut restarted_host = fresh_host();
    let mut reopened = fixture.open(&restarted_host);
    rejected(
        reopened.begin_read(&restarted_host, "draft:cycles"),
        "permission_denied",
    );
    approve(&mut restarted_host);
    expect_record(
        &mut reopened,
        &restarted_host,
        "draft:cycles",
        revision + 1,
        SECOND,
    );
    reopened.close().unwrap();
    drop(reopened);
    fixture.assert_encrypted(&[FIRST, SECOND]);

    lock_samples.sort_unstable();
    unlock_samples.sort_unstable();
    println!(
        "storage_lock_summary cycles={} lock_p50_us={:.3} lock_p95_us={:.3} lock_p99_us={:.3} lock_max_us={:.3} unlock_p50_us={:.3} unlock_p95_us={:.3} unlock_p99_us={:.3} unlock_max_us={:.3}",
        CYCLES,
        percentile_microseconds(&lock_samples, 50),
        percentile_microseconds(&lock_samples, 95),
        percentile_microseconds(&lock_samples, 99),
        lock_samples.last().unwrap().as_secs_f64() * 1_000_000.0,
        percentile_microseconds(&unlock_samples, 50),
        percentile_microseconds(&unlock_samples, 95),
        percentile_microseconds(&unlock_samples, 99),
        unlock_samples.last().unwrap().as_secs_f64() * 1_000_000.0,
    );
}
