//! Closed backups, genuine reader contention and expiration at receipt delivery.
//! All faults remain private to the native fixture and retain explicit owners.

use super::*;
use crate::{Context, DataKey, Limits, SealedKey};
use ekdys_core::{Capability, Consent, Manifest, Permission};
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use zeroize::Zeroizing;

const PLUGIN: &str = "dev.ekdys.backup";
const ORIGINAL: &[u8] = b"EKDYS_SYNTHETIC_BACKUP_ORIGINAL";
const UPDATED: &[u8] = b"EKDYS_SYNTHETIC_BACKUP_UPDATED";

struct Fixture {
    directory: PathBuf,
    context: Context,
    root: Zeroizing<[u8; 32]>,
    source_key: SealedKey,
    backup_key: SealedKey,
}

impl Fixture {
    fn new() -> Self {
        let random = SystemRandom::new();
        let mut identifier = [0; 16];
        let mut root = Zeroizing::new([0; 32]);
        random.fill(&mut identifier).unwrap();
        random.fill(root.as_mut()).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ekdys-backup-{:032x}",
            u128::from_ne_bytes(identifier)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        for name in ["source", "backup", "restored", "replacement"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(directory.join(name))
                .unwrap();
        }
        let context = Context::new(
            identifier,
            PLUGIN,
            "private",
            Limits::new(4, 262_144).unwrap(),
        )
        .unwrap();
        let source_key = SealedKey::generate(Zeroizing::new(*root), &context, 1).unwrap();
        let backup_key = SealedKey::generate(Zeroizing::new(*root), &context, 1).unwrap();
        Self {
            directory,
            context,
            root,
            source_key,
            backup_key,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name).join("records.db")
    }

    fn key(&self, source: bool) -> DataKey {
        let sealed = if source {
            &self.source_key
        } else {
            &self.backup_key
        };
        SealedKey::open(
            sealed.as_bytes(),
            &sealed.hash(),
            Zeroizing::new(*self.root),
            &self.context,
            1,
        )
        .unwrap()
    }

    fn source(&self, host: &Host) -> Store {
        let mut store = Store::create(
            &self.path("source"),
            self.key(true),
            self.context.clone(),
            host,
        )
        .unwrap();
        assert_eq!(write(&mut store, host, None, ORIGINAL), 1);
        assert_eq!(write(&mut store, host, Some(1), UPDATED), 2);
        store
    }

    fn committed_copy(&self, source: &mut Store, host: &Host) -> Store {
        source
            .begin_copy(host, &self.path("backup"), self.key(false), &|| false)
            .unwrap()
            .commit(host)
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).expect("remove only the owned backup fixture");
    }
}

fn installed_host() -> Host {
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
                purpose: "Back up synthetic private records and explicitly recover them".into(),
                required: false,
            })
            .collect(),
    })
    .unwrap();
    host.enable(PLUGIN).unwrap();
    host
}

fn approve(host: &mut Host, lifetime: Duration) {
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        host.decide(PLUGIN, capability, Consent::Allow, lifetime)
            .unwrap();
    }
}

fn authorized_host() -> Host {
    let mut host = installed_host();
    approve(&mut host, Duration::from_secs(60));
    host
}

fn write(store: &mut Store, host: &Host, expected: Option<u64>, bytes: &[u8]) -> u64 {
    store
        .begin_write(host, "draft", expected, bytes, crate::Compression::Disabled)
        .unwrap()
        .commit(host)
        .unwrap()
}

fn assert_record(store: &mut Store, host: &Host, revision: u64, bytes: &[u8]) {
    let record = store
        .begin_read(host, "draft")
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, revision);
    assert!(record.value.as_slice() == bytes, "backup_record_mismatch");
}

fn assert_receipt(path: &Path, receipt: &BackupReceipt) {
    let bytes = fs::read(path).unwrap();
    assert_eq!(bytes.len() as u64, receipt.bytes());
    assert_eq!(digest(&SHA256, &bytes).as_ref(), receipt.ciphertext_hash());
    assert!(!bytes.starts_with(b"SQLite format 3\0"));
    for value in [ORIGINAL, UPDATED] {
        assert!(
            !bytes.windows(value.len()).any(|window| window == value),
            "backup_plaintext_visible"
        );
    }
    let metadata = fs::symlink_metadata(path).unwrap();
    assert_eq!(metadata.nlink(), 1);
    assert_eq!(metadata.mode() & 0o777, 0o600);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn closed_backup_relocates_without_sidecars_and_requires_fresh_permission_before_cas() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.source(&host);
    let usage = source.usage;
    let receipt = source
        .begin_copy(&host, &fixture.path("backup"), fixture.key(false), &|| {
            false
        })
        .unwrap()
        .commit_backup(&host)
        .unwrap();
    assert_receipt(&fixture.path("backup"), &receipt);
    assert!(source.usage == usage);
    assert_eq!(write(&mut source, &host, Some(2), ORIGINAL), 3);
    source.close().unwrap();
    drop(source);
    fs::copy(fixture.path("backup"), fixture.path("restored")).unwrap();
    fs::remove_file(fixture.path("source")).unwrap();
    fs::remove_file(fixture.path("backup")).unwrap();
    assert_receipt(&fixture.path("restored"), &receipt);
    let mut fresh_host = installed_host();
    let mut restored = Store::open(
        &fixture.path("restored"),
        fixture.key(false),
        fixture.context.clone(),
        &fresh_host,
    )
    .unwrap();
    assert_eq!(
        restored.begin_read(&fresh_host, "draft").err(),
        Some("permission_denied")
    );
    approve(&mut fresh_host, Duration::from_secs(60));
    assert!(restored.usage == usage);
    assert_record(&mut restored, &fresh_host, 2, UPDATED);
    assert_eq!(write(&mut restored, &fresh_host, Some(2), ORIGINAL), 3);
    assert_eq!(
        restored
            .begin_write(
                &fresh_host,
                "draft",
                Some(2),
                UPDATED,
                crate::Compression::Disabled
            )
            .err(),
        Some("storage_revision_conflict")
    );
    restored.close().unwrap();
}

#[test]
fn checkpoint_contention_returns_no_receipt_and_a_new_explicit_backup_recovers() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.source(&host);
    let mut target = fixture.committed_copy(&mut source, &host);
    // A genuine second encrypted reader pins the older WAL snapshot. It is a
    // private fault owner, never another production Store or lease bypass.
    let reader = crate::connection::open(
        &target.location,
        fixture.key(false).into_bytes(&fixture.context).unwrap(),
    )
    .unwrap_or_else(|_| panic!("backup_reader_open_failed"));
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM ekdys_records")
        .unwrap();
    target
        .connection()
        .unwrap()
        .execute_batch("UPDATE ekdys_context SET revision=revision+1")
        .unwrap();
    assert_eq!(
        target.backup_receipt(&host).err(),
        Some("storage_backup_committed_checkpoint_busy")
    );
    assert!(target.connection.is_none());
    reader.execute_batch("ROLLBACK").unwrap();
    assert!(crate::connection::close(reader).is_ok());
    drop(target);
    assert_record(&mut source, &host, 2, UPDATED);
    let receipt = source
        .begin_copy(
            &host,
            &fixture.path("replacement"),
            fixture.key(false),
            &|| false,
        )
        .unwrap()
        .commit_backup(&host)
        .unwrap();
    assert_receipt(&fixture.path("replacement"), &receipt);
    source.close().unwrap();
}

#[test]
fn permission_expiring_during_checkpoint_withholds_receipt_after_committed_cleanup() {
    let fixture = Fixture::new();
    let mut host = authorized_host();
    let mut source = fixture.source(&host);
    let mut target = fixture.committed_copy(&mut source, &host);
    let checkpoints = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&checkpoints);
    target
        .connection
        .as_mut()
        .unwrap()
        .authorizer(Some(move |context: AuthContext<'_>| {
            if let AuthAction::Pragma {
                pragma_name: "wal_checkpoint",
                ..
            } = context.action
            {
                counted.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1500));
            }
            Authorization::Allow
        }))
        .unwrap();
    approve(&mut host, Duration::from_secs(1));
    assert_eq!(
        target.backup_receipt(&host).err(),
        Some("storage_backup_committed_authorization_failed")
    );
    assert_eq!(checkpoints.load(Ordering::SeqCst), 1);
    assert!(target.connection.is_none());
    drop(target);
    let fresh_host = authorized_host();
    let mut reopened = Store::open(
        &fixture.path("backup"),
        fixture.key(false),
        fixture.context.clone(),
        &fresh_host,
    )
    .unwrap();
    assert_record(&mut reopened, &fresh_host, 2, UPDATED);
    reopened.close().unwrap();
    approve(&mut host, Duration::from_secs(60));
    assert_record(&mut source, &host, 2, UPDATED);
    source.close().unwrap();
}

#[test]
fn closed_hash_rejects_unowned_sidecars_and_multiple_links_without_deleting_them() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.source(&host);
    let mut target = fixture.committed_copy(&mut source, &host);
    target.close().unwrap();
    let original = fs::read(fixture.path("backup")).unwrap();
    let alias = fixture.directory.join("replacement/alias.db");
    fs::hard_link(fixture.path("backup"), &alias).unwrap();
    assert_eq!(
        target.location.backup_hash().err(),
        Some("storage_backup_committed_file_failed")
    );
    assert!(alias.is_file());
    fs::remove_file(alias).unwrap();
    let sidecar = fixture.directory.join("backup/records.db-wal");
    fs::write(&sidecar, b"synthetic unowned sidecar").unwrap();
    assert_eq!(
        target.location.backup_hash().err(),
        Some("storage_backup_committed_file_failed")
    );
    assert_eq!(fs::read(&sidecar).unwrap(), b"synthetic unowned sidecar");
    fs::remove_file(sidecar).unwrap();
    let (hash, bytes) = target.location.backup_hash().unwrap();
    assert_eq!(digest(&SHA256, &original).as_ref(), hash);
    assert_eq!(original.len() as u64, bytes);
    source.close().unwrap();
}
