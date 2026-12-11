//! A private child encounters a real file-growth refusal, closes its owner,
//! and a separate child recovers through a freshly authorized Host. This is
//! neither a disk-capacity, fsync-failure nor power-loss qualification.

use super::*;
use nix::{errno::Errno, fcntl::OFlag, unistd::read};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::{
        fd::AsFd,
        unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

const MODE: &str = "EKDYS_STORAGE_FILE_FAILURE_MODE";
const DIRECTORY: &str = "EKDYS_STORAGE_FILE_FAILURE_DIRECTORY";
const NAMESPACE: &str = "subject:synthetic-file-failure";
const ORIGINAL_VALUE: &[u8] = b"EKDYS_SYNTHETIC_FILE_FAILURE_ORIGINAL";
const CANDIDATE_VALUE: &[u8] = b"EKDYS_SYNTHETIC_FILE_FAILURE_CANDIDATE";
const RECOVERED_VALUE: &[u8] = b"EKDYS_SYNTHETIC_FILE_FAILURE_RECOVERED";
const COPY_RECORDS: usize = 4;
const FILE_GROWTH_LIMIT: u64 = 65_536;

struct FileFailure {
    directory: PathBuf,
    root: Zeroizing<[u8; 32]>,
    source_hash: [u8; 32],
    target_hash: [u8; 32],
    context: Context,
}

fn read_exact_pipe(input: &impl AsFd, mut bytes: &mut [u8]) {
    while !bytes.is_empty() {
        match read(input, bytes) {
            Ok(0) => panic!("file-failure input ended before its exact length"),
            Ok(count) => bytes = &mut bytes[count..],
            Err(Errno::EINTR) => continue,
            Err(_) => panic!("file-failure input could not be read"),
        }
    }
}

fn private(metadata: &fs::Metadata, directory: bool) {
    assert_eq!(metadata.uid(), nix::unistd::geteuid().as_raw());
    assert_eq!(metadata.mode() & 0o077, 0);
    if directory {
        assert!(metadata.is_dir(), "file-failure directory type");
    } else {
        assert!(metadata.is_file(), "file-failure key type");
        assert_eq!(metadata.nlink(), 1);
    }
}

fn open_private(path: &Path) -> File {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK).bits())
        .open(path)
        .expect("open private sealed key");
    private(&file.metadata().unwrap(), false);
    file
}

fn hex(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(64);
    for byte in bytes {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 15)]));
    }
    encoded
}

impl FileFailure {
    fn receive() -> Self {
        let input = std::io::stdin();
        let mut root = Zeroizing::new([0; 32]);
        let mut source_hash = [0; 32];
        let mut target_hash = [0; 32];
        read_exact_pipe(&input, root.as_mut());
        read_exact_pipe(&input, &mut source_hash);
        read_exact_pipe(&input, &mut target_hash);
        let mut extra = [0; 1];
        loop {
            match read(&input, &mut extra) {
                Ok(0) => break,
                Err(Errno::EINTR) => continue,
                _ => panic!("file-failure input exceeds its exact length"),
            }
        }
        let directory = PathBuf::from(std::env::var_os(DIRECTORY).expect("fixture directory"));
        let metadata = directory.symlink_metadata().unwrap();
        private(&metadata, true);
        assert!(!metadata.file_type().is_symlink());
        let context = Context::new(
            [0x53; 16],
            PLUGIN,
            NAMESPACE,
            Limits::new(
                COPY_RECORDS as u32,
                (COPY_RECORDS * MAX_RECORD_BYTES) as u64,
            )
            .unwrap(),
        )
        .unwrap();
        Self {
            directory,
            root,
            source_hash,
            target_hash,
            context,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name).join("records.db")
    }

    fn key(&self, source: bool) -> DataKey {
        let name = if source {
            "source.sealed"
        } else {
            "target.sealed"
        };
        self.selected_key(
            name,
            if source {
                &self.source_hash
            } else {
                &self.target_hash
            },
        )
    }

    fn selected_key(&self, name: &str, hash: &[u8; 32]) -> DataKey {
        let mut envelope = Zeroizing::new([0; crate::SEALED_KEY_BYTES]);
        let mut file = open_private(&self.directory.join("keys").join(name));
        assert_eq!(
            file.metadata().unwrap().len(),
            crate::SEALED_KEY_BYTES as u64
        );
        std::io::Read::read_exact(&mut file, envelope.as_mut()).unwrap();
        SealedKey::open(
            envelope.as_slice(),
            hash,
            Zeroizing::new(*self.root),
            &self.context,
            KEY_EPOCH,
        )
        .unwrap()
    }

    fn retain_key(&self, name: &str, sealed: &SealedKey) {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC).bits())
            .open(self.directory.join("keys").join(name))
            .expect("retain only a new sealed key");
        file.write_all(sealed.as_bytes()).unwrap();
        file.sync_all().unwrap();
    }

    fn prepare(&mut self, copy: bool) {
        assert_eq!(
            self.source_hash, [0; 32],
            "prepare has no inherited selection"
        );
        assert_eq!(
            self.target_hash, [0; 32],
            "prepare has no inherited selection"
        );
        for name in ["source", "target", "recovery", "keys"] {
            let metadata = self.directory.join(name).symlink_metadata().unwrap();
            private(&metadata, true);
            assert!(!metadata.file_type().is_symlink());
        }
        let source =
            SealedKey::generate(Zeroizing::new(*self.root), &self.context, KEY_EPOCH).unwrap();
        let target =
            SealedKey::generate(Zeroizing::new(*self.root), &self.context, KEY_EPOCH).unwrap();
        self.retain_key("source.sealed", &source);
        self.retain_key("target.sealed", &target);
        File::open(self.directory.join("keys"))
            .unwrap()
            .sync_all()
            .unwrap();
        self.source_hash = source.hash();
        self.target_hash = target.hash();
        let host = authorized_host();
        let mut store = Store::create(
            &self.path("source"),
            self.key(true),
            self.context.clone(),
            &host,
        )
        .unwrap();
        if copy {
            for index in 0..COPY_RECORDS {
                let value = copy_value(index);
                let record = format!("draft:{index}");
                assert_eq!(
                    store
                        .begin_write(&host, &record, None, &value, crate::Compression::Disabled)
                        .unwrap()
                        .commit(&host),
                    Ok(index as u64 + 1)
                );
            }
            expect_copy(&mut store, &host);
        } else {
            assert_eq!(write(&mut store, &host, None, ORIGINAL_VALUE), 1);
            expect_write(&mut store, &host, 1, ORIGINAL_VALUE);
        }
        store.close().unwrap();
        drop(store);
        println!(
            "\nstorage_file_failure_prepared {} {}",
            hex(&self.source_hash),
            hex(&self.target_hash)
        );
        std::io::stdout().flush().unwrap();
    }

    fn prove_file_growth_refused(&self) {
        let path = self.directory.join("growth.probe");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC).bits())
            .open(&path)
            .unwrap();
        let error = file.write_at(&[0], FILE_GROWTH_LIMIT).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(nix::libc::EFBIG));
        assert_eq!(file.metadata().unwrap().len(), 0);
        drop(file);
        fs::remove_file(path).unwrap();
    }

    fn open_source(&self, host: &Host) -> Store {
        Store::open(
            &self.path("source"),
            self.key(true),
            self.context.clone(),
            host,
        )
        .unwrap()
    }

    fn fail_write(&self) {
        self.prove_file_growth_refused();
        let host = authorized_host();
        let mut store = self.open_source(&host);
        expect_write(&mut store, &host, 1, ORIGINAL_VALUE);
        let before = store.usage;
        let value = filled(CANDIDATE_VALUE, MAX_RECORD_BYTES);
        let pending = store
            .begin_write(&host, RECORD, Some(1), &value, crate::Compression::Disabled)
            .expect("normal update must reach the prepared transaction");
        assert_eq!(pending.commit(&host), Err("storage_commit_unknown"));
        assert!(
            store.usage == before,
            "failed commit must not advance owner usage"
        );
        assert_eq!(
            store.begin_read(&host, RECORD).err(),
            Some("storage_unavailable")
        );
        assert_eq!(
            store
                .begin_write(
                    &host,
                    RECORD,
                    Some(1),
                    RECOVERED_VALUE,
                    crate::Compression::Disabled
                )
                .err(),
            Some("storage_unavailable")
        );
        // The original owner must release its native handle while EFBIG remains
        // effective. Only dropping the owner releases its directory lease.
        store
            .close()
            .expect("explicit close after refused file growth");
        assert_eq!(
            Store::open(
                &self.path("source"),
                self.key(true),
                self.context.clone(),
                &host
            )
            .err(),
            Some("storage_busy")
        );
        drop(store);
        println!("\nstorage_file_failure_observed write storage_commit_unknown");
        std::io::stdout().flush().unwrap();
    }

    fn fail_copy(&self) {
        self.prove_file_growth_refused();
        let host = authorized_host();
        let mut source = self.open_source(&host);
        expect_copy(&mut source, &host);
        let before = source.usage;
        let pending = source
            .begin_copy(&host, &self.path("target"), self.key(false), &|| false)
            .expect("normal copy must reach the prepared transaction");
        assert_eq!(pending.commit(&host).err(), Some("storage_commit_unknown"));
        assert!(
            source.usage == before,
            "target failure must preserve source usage"
        );
        expect_copy(&mut source, &host);
        self.reject_failed_target(&host);
        source
            .close()
            .expect("healthy source closes while target growth remains refused");
        assert_eq!(
            Store::open(
                &self.path("source"),
                self.key(true),
                self.context.clone(),
                &host
            )
            .err(),
            Some("storage_busy")
        );
        drop(source);
        println!("\nstorage_file_failure_observed copy storage_commit_unknown");
        std::io::stdout().flush().unwrap();
    }

    fn reject_failed_target(&self, host: &Host) {
        assert_eq!(
            Store::open(
                &self.path("target"),
                self.key(false),
                self.context.clone(),
                host
            )
            .err(),
            Some("storage_schema_failed")
        );
        assert_eq!(
            Store::create(
                &self.path("target"),
                self.key(false),
                self.context.clone(),
                host
            )
            .err(),
            Some("storage_exists")
        );
    }

    fn recover(&self, copy: bool) {
        let mut host = installed_host();
        let mut source = self.open_source(&host);
        assert_eq!(
            source.begin_read(&host, RECORD).err(),
            Some("plugin_disabled")
        );
        assert_eq!(
            source
                .begin_write(
                    &host,
                    RECORD,
                    Some(1),
                    RECOVERED_VALUE,
                    crate::Compression::Disabled
                )
                .err(),
            Some("plugin_disabled")
        );
        assert_eq!(host.enable(PLUGIN).unwrap_err().code(), "permission_denied");
        approve(&mut host);
        let mut recovery_hash = None;
        if copy {
            expect_copy(&mut source, &host);
            self.reject_failed_target(&host);
            let recovery_key =
                SealedKey::generate(Zeroizing::new(*self.root), &self.context, KEY_EPOCH).unwrap();
            self.retain_key("recovery.sealed", &recovery_key);
            File::open(self.directory.join("keys"))
                .unwrap()
                .sync_all()
                .unwrap();
            let hash = recovery_key.hash();
            recovery_hash = Some(hash);
            let mut recovered = source
                .begin_copy(
                    &host,
                    &self.path("recovery"),
                    self.selected_key("recovery.sealed", &hash),
                    &|| false,
                )
                .unwrap()
                .commit(&host)
                .unwrap();
            expect_copy(&mut recovered, &host);
            recovered.close().unwrap();
            drop(recovered);
            let mut recovered = Store::open(
                &self.path("recovery"),
                self.selected_key("recovery.sealed", &hash),
                self.context.clone(),
                &host,
            )
            .unwrap();
            expect_copy(&mut recovered, &host);
            recovered.close().unwrap();
            drop(recovered);
            assert_eq!(
                source
                    .begin_write(
                        &host,
                        "draft:0",
                        Some(2),
                        RECOVERED_VALUE,
                        crate::Compression::Disabled
                    )
                    .err(),
                Some("storage_revision_conflict")
            );
            assert_eq!(
                source
                    .begin_write(
                        &host,
                        "draft:0",
                        Some(1),
                        RECOVERED_VALUE,
                        crate::Compression::Disabled
                    )
                    .unwrap()
                    .commit(&host),
                Ok(2)
            );
            assert_eq!(
                source
                    .begin_write(
                        &host,
                        "draft:0",
                        Some(1),
                        RECOVERED_VALUE,
                        crate::Compression::Disabled
                    )
                    .err(),
                Some("storage_revision_conflict")
            );
        } else {
            expect_write(&mut source, &host, 1, ORIGINAL_VALUE);
            assert_eq!(
                source
                    .begin_write(
                        &host,
                        RECORD,
                        Some(2),
                        RECOVERED_VALUE,
                        crate::Compression::Disabled
                    )
                    .err(),
                Some("storage_revision_conflict")
            );
            assert_eq!(write(&mut source, &host, Some(1), RECOVERED_VALUE), 2);
            assert_eq!(
                source
                    .begin_write(
                        &host,
                        RECORD,
                        Some(1),
                        RECOVERED_VALUE,
                        crate::Compression::Disabled
                    )
                    .err(),
                Some("storage_revision_conflict")
            );
            expect_write(&mut source, &host, 2, RECOVERED_VALUE);
        }
        source.close().unwrap();
        drop(source);
        let mut source = self.open_source(&host);
        if copy {
            expect_updated_copy(&mut source, &host);
        } else {
            expect_write(&mut source, &host, 2, RECOVERED_VALUE);
        }
        source.close().unwrap();
        drop(source);
        if let Some(hash) = recovery_hash {
            println!("\nstorage_file_failure_recovered copy {}", hex(&hash));
        } else {
            println!("\nstorage_file_failure_recovered write");
        }
        std::io::stdout().flush().unwrap();
    }
}

fn approve(host: &mut Host) {
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        host.decide(PLUGIN, capability, Consent::Allow, Duration::from_secs(60))
            .unwrap();
    }
    host.enable(PLUGIN).unwrap();
}

fn filled(marker: &[u8], length: usize) -> Zeroizing<Vec<u8>> {
    let mut value = Zeroizing::new(vec![0; length]);
    for (index, byte) in value.iter_mut().enumerate() {
        *byte = marker[index % marker.len()];
    }
    value
}

fn copy_value(index: usize) -> Zeroizing<Vec<u8>> {
    let mut value = filled(ORIGINAL_VALUE, MAX_RECORD_BYTES);
    value[MAX_RECORD_BYTES - 1] = index as u8;
    value
}

fn expect_write(store: &mut Store, host: &Host, revision: u64, value: &[u8]) {
    expect_record(store, host, revision, value);
    assert_eq!(store.usage.revision, revision as i64 + 1);
    assert_eq!(store.usage.records, 1);
    assert_eq!(store.usage.bytes, value.len() as i64);
}

fn expect_copy(store: &mut Store, host: &Host) {
    for index in 0..COPY_RECORDS {
        let record = store
            .begin_read(host, &format!("draft:{index}"))
            .unwrap()
            .finish(host)
            .unwrap()
            .unwrap();
        assert_eq!(record.revision, index as u64 + 1);
        assert!(
            record.value.as_slice() == copy_value(index).as_slice(),
            "copy record content mismatch"
        );
    }
    assert_eq!(store.usage.revision, COPY_RECORDS as i64 + 1);
    assert_eq!(store.usage.records, COPY_RECORDS as i64);
    assert_eq!(store.usage.bytes, (COPY_RECORDS * MAX_RECORD_BYTES) as i64);
}

fn expect_updated_copy(store: &mut Store, host: &Host) {
    for index in 0..COPY_RECORDS {
        let record = store
            .begin_read(host, &format!("draft:{index}"))
            .unwrap()
            .finish(host)
            .unwrap()
            .unwrap();
        let expected = if index == 0 {
            Zeroizing::new(RECOVERED_VALUE.to_vec())
        } else {
            copy_value(index)
        };
        let revision = if index == 0 { 2 } else { index as u64 + 1 };
        assert_eq!(record.revision, revision);
        assert!(
            record.value.as_slice() == expected.as_slice(),
            "updated copy content mismatch"
        );
    }
    assert_eq!(store.usage.revision, COPY_RECORDS as i64 + 2);
    assert_eq!(store.usage.records, COPY_RECORDS as i64);
    assert_eq!(
        store.usage.bytes,
        ((COPY_RECORDS - 1) * MAX_RECORD_BYTES + RECOVERED_VALUE.len()) as i64
    );
}

#[test]
#[ignore = "run only through the bounded private file-failure supervisor"]
fn file_growth_failure_child() {
    let mode = std::env::var(MODE).expect("explicit file-failure child mode");
    let mut fixture = FileFailure::receive();
    match mode.as_str() {
        "prepare-write" => fixture.prepare(false),
        "fail-write" => fixture.fail_write(),
        "recover-write" => fixture.recover(false),
        "prepare-copy" => fixture.prepare(true),
        "fail-copy" => fixture.fail_copy(),
        "recover-copy" => fixture.recover(true),
        _ => panic!("unknown file-failure child mode"),
    }
}
