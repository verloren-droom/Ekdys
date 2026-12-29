//! Real SQLCipher metadata/record corruption is rejected by the source owner.
//! Actual rejected rollback instructions keep explicit snapshot owners.

use super::*;
use crate::store::tests::RejectedTransactions;
use crate::{Limits, MAX_RECORD_BYTES, SealedKey};
use ekdys_core::{Capability, Consent, Manifest, Permission};
use ring::rand::{SecureRandom, SystemRandom};
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf, time::Duration};
use zeroize::Zeroizing;

const PLUGIN: &str = "dev.ekdys.handoff-faults";
const RECORD: &str = "draft:private";
const ORIGINAL: &[u8] = b"EKDYS_SYNTHETIC_HANDOFF_ORIGINAL";
const CURRENT: &[u8] = b"EKDYS_SYNTHETIC_HANDOFF_CURRENT";
const EPOCH: u64 = 1;

struct Fixture {
    directory: PathBuf,
    context: Context,
    root: Zeroizing<[u8; 32]>,
    source_key: SealedKey,
    target_key: SealedKey,
}

impl Fixture {
    fn new() -> Self {
        let random = SystemRandom::new();
        let mut root = Zeroizing::new([0; 32]);
        let mut identifier = [0; 16];
        let mut store_id = [0; 16];
        random.fill(root.as_mut()).unwrap();
        random.fill(&mut identifier).unwrap();
        random.fill(&mut store_id).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ekdys-handoff-faults-{:032x}",
            u128::from_ne_bytes(identifier)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        for name in ["source", "target", "recovered"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(directory.join(name))
                .unwrap();
        }
        let context = Context::new(
            store_id,
            PLUGIN,
            "subject:synthetic",
            Limits::new(4, 4 * MAX_RECORD_BYTES as u64).unwrap(),
        )
        .unwrap();
        let source_key = SealedKey::generate(Zeroizing::new(*root), &context, EPOCH).unwrap();
        let target_key = SealedKey::generate(Zeroizing::new(*root), &context, EPOCH).unwrap();
        Self {
            directory,
            context,
            root,
            source_key,
            target_key,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name).join("records.db")
    }

    fn key(&self, source: bool) -> DataKey {
        let sealed = if source {
            &self.source_key
        } else {
            &self.target_key
        };
        SealedKey::open(
            sealed.as_bytes(),
            &sealed.hash(),
            Zeroizing::new(*self.root),
            &self.context,
            EPOCH,
        )
        .unwrap()
    }

    fn source(&self, host: &Host) -> Store {
        let mut source = Store::create(
            &self.path("source"),
            self.key(true),
            self.context.clone(),
            host,
        )
        .unwrap();
        assert_eq!(write(&mut source, host, None, ORIGINAL), 1);
        assert_eq!(write(&mut source, host, Some(1), CURRENT), 2);
        source
            .begin_copy(host, &self.path("target"), self.key(false), &|| false)
            .unwrap()
            .commit(host)
            .unwrap()
            .close()
            .unwrap();
        source
    }

    fn open_target(&self, name: &str, host: &Host) -> crate::Result<Store> {
        Store::open(
            &self.path(name),
            self.key(false),
            self.context.clone(),
            host,
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).expect("remove only the owned handoff-fault fixture");
    }
}

fn authorized_host() -> Host {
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
                purpose: "Reconcile synthetic encrypted copies and reject corrupted source data"
                    .into(),
                required: true,
            })
            .collect(),
    })
    .unwrap();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        host.decide(PLUGIN, capability, Consent::Allow, Duration::from_secs(60))
            .unwrap();
    }
    host.enable(PLUGIN).unwrap();
    host
}

fn write(store: &mut Store, host: &Host, revision: Option<u64>, value: &[u8]) -> u64 {
    store
        .begin_write(host, RECORD, revision, value, crate::Compression::Disabled)
        .unwrap()
        .commit(host)
        .unwrap()
}

fn expect_record(store: &mut Store, host: &Host, revision: u64, expected: &[u8]) {
    let record = store
        .begin_read(host, RECORD)
        .unwrap()
        .finish(host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, revision);
    assert!(
        record.value.as_slice() == expected,
        "handoff_record_mismatch"
    );
}

fn reject_corrupted_source(sql: &str, expected_error: &str) {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.source(&host);
    // These are actual authenticated SQLCipher writes within valid SQLite
    // CHECK ranges. They violate the product metadata invariant, not encryption.
    source.connection().unwrap().execute_batch(sql).unwrap();
    assert_eq!(
        source
            .begin_handoff(&host, &fixture.path("target"), fixture.key(false), &|| {
                false
            })
            .err(),
        Some(expected_error),
    );
    assert!(matches!(source.state, State::Retired));
    assert!(source.connection.as_ref().unwrap().is_autocommit());
    assert_eq!(
        source.begin_read(&host, RECORD).err(),
        Some("storage_unavailable")
    );
    assert_eq!(
        source.unlock(fixture.key(true), &host),
        Err("storage_unavailable")
    );
    source.close().unwrap();
    drop(source);
    let new_host = authorized_host();
    let mut target = fixture.open_target("target", &new_host).unwrap();
    expect_record(&mut target, &new_host, 2, CURRENT);
    target.close().unwrap();
    drop(target);
}

#[test]
fn changed_source_metadata_retires_only_source_after_handoff_refusal() {
    reject_corrupted_source(
        "UPDATE ekdys_context SET revision=revision+1 WHERE id=1",
        "storage_revision_conflict",
    );
}

#[test]
fn out_of_range_source_record_revision_retires_source_and_preserves_valid_copy() {
    reject_corrupted_source(
        "UPDATE ekdys_records SET revision=revision+100",
        "storage_record_failed",
    );
}

#[test]
fn corrupted_target_releases_its_owner_and_healthy_source_can_prepare_new_handoff() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.source(&host);
    let mut target = fixture.open_target("target", &host).unwrap();
    target
        .connection()
        .unwrap()
        .execute_batch("UPDATE ekdys_records SET revision=revision+100")
        .unwrap();
    target.close().unwrap();
    drop(target);
    assert_eq!(
        source
            .begin_handoff(&host, &fixture.path("target"), fixture.key(false), &|| {
                false
            })
            .err(),
        Some("storage_record_failed"),
    );
    assert!(matches!(source.state, State::Ready));
    assert!(source.connection().unwrap().is_autocommit());
    expect_record(&mut source, &host, 2, CURRENT);
    assert_eq!(write(&mut source, &host, Some(2), ORIGINAL), 3);
    source
        .begin_copy(
            &host,
            &fixture.path("recovered"),
            fixture.key(false),
            &|| false,
        )
        .unwrap()
        .commit(&host)
        .unwrap()
        .close()
        .unwrap();
    source
        .begin_handoff(
            &host,
            &fixture.path("recovered"),
            fixture.key(false),
            &|| false,
        )
        .unwrap()
        .commit(&host)
        .unwrap();
    assert!(matches!(source.state, State::Retired));
    assert!(source.connection.is_none());
    source.close().unwrap();
    drop(source);
    let new_host = authorized_host();
    let mut recovered = fixture.open_target("recovered", &new_host).unwrap();
    expect_record(&mut recovered, &new_host, 3, ORIGINAL);
    assert_eq!(write(&mut recovered, &new_host, Some(3), CURRENT), 4);
    recovered.close().unwrap();
    drop(recovered);
}

#[test]
fn rejected_source_snapshot_rollback_is_not_retried_by_handoff_drop() {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.source(&host);
    let expected = source.usage;
    let rejected = RejectedTransactions::install(source.connection.as_mut().unwrap(), false);
    assert_eq!(
        source
            .begin_handoff(&host, &fixture.path("target"), fixture.key(false), &|| {
                false
            })
            .err(),
        Some("storage_source_rollback_failed"),
    );
    rejected.assert_attempts(0, 1);
    assert!(matches!(source.state, State::Retired));
    assert!(!source.connection.as_ref().unwrap().is_autocommit());
    assert!(source.usage == expected);
    assert_eq!(
        source.begin_read(&host, RECORD).err(),
        Some("storage_unavailable")
    );
    assert_eq!(
        source.unlock(fixture.key(true), &host),
        Err("storage_unavailable")
    );
    assert_eq!(
        Store::open(
            &fixture.path("source"),
            fixture.key(true),
            fixture.context.clone(),
            &host
        )
        .err(),
        Some("storage_busy"),
    );
    RejectedTransactions::remove(source.connection.as_mut().unwrap());
    source.close().unwrap();
    drop(source);

    let fresh_host = authorized_host();
    let mut target = fixture.open_target("target", &fresh_host).unwrap();
    expect_record(&mut target, &fresh_host, 2, CURRENT);
    assert_eq!(write(&mut target, &fresh_host, Some(2), ORIGINAL), 3);
    target.close().unwrap();
    drop(target);
}

fn reject_snapshot_cleanup(reject_source: bool) {
    let fixture = Fixture::new();
    let host = authorized_host();
    let mut source = fixture.source(&host);
    let expected = source.usage;
    let mut pending = source
        .begin_handoff(&host, &fixture.path("target"), fixture.key(false), &|| {
            false
        })
        .unwrap();
    let source_rejected = reject_source
        .then(|| RejectedTransactions::install(pending.source.connection.as_mut().unwrap(), false));
    let target_rejected = RejectedTransactions::install(
        pending
            .target
            .as_mut()
            .unwrap()
            .connection
            .as_mut()
            .unwrap(),
        false,
    );
    // Re-enter the original comparison with native authorizers installed on
    // its two actual connections; no production fault hook or fake result.
    let expected_error = if reject_source {
        "storage_handoff_rollback_failed"
    } else {
        "storage_target_rollback_failed"
    };
    assert_eq!(pending.compare(&host), Err(expected_error));
    assert!(!pending.source_rollback_pending);
    assert!(!pending.target_rollback_pending);
    assert_eq!(pending.reject(expected_error), expected_error);
    target_rejected.assert_attempts(0, 1);
    assert!(source.usage == expected);
    if let Some(rejected) = source_rejected {
        rejected.assert_attempts(0, 1);
        assert!(matches!(source.state, State::Retired));
        assert!(!source.connection.as_ref().unwrap().is_autocommit());
        assert_eq!(
            source.begin_read(&host, RECORD).err(),
            Some("storage_unavailable")
        );
        RejectedTransactions::remove(source.connection.as_mut().unwrap());
    } else {
        assert!(matches!(source.state, State::Ready));
        assert!(source.connection().unwrap().is_autocommit());
        expect_record(&mut source, &host, 2, CURRENT);
        assert_eq!(write(&mut source, &host, Some(2), ORIGINAL), 3);
    }
    source.close().unwrap();
    drop(source);

    let fresh_host = authorized_host();
    let mut target = fixture.open_target("target", &fresh_host).unwrap();
    expect_record(&mut target, &fresh_host, 2, CURRENT);
    assert_eq!(write(&mut target, &fresh_host, Some(2), ORIGINAL), 3);
    target.close().unwrap();
    drop(target);
}

#[test]
fn rejected_target_snapshot_rollback_is_not_retried_during_candidate_close() {
    reject_snapshot_cleanup(false);
}

#[test]
fn both_rejected_snapshot_rollbacks_are_attempted_once_before_owner_cleanup() {
    reject_snapshot_cleanup(true);
}
