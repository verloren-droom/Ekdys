//! Real service/actor key supply using the admitted fixed-view application and
//! the actual JavaScript worker. Record verification remains a trusted Rust
//! operation; these commands do not expose record data to JavaScript or HTTP.

use super::startup_credentials::{provider_input, provider_response};
use super::*;
use ekdys_core::{Capability, Consent, Host, Manifest};
use ekdys_server::{
    authorization::sealed::AuthorizationKey,
    authorization::state::AuthorizationStateStore,
    bootstrap::credentials::{BootstrapConfiguration, BootstrapTrust},
    bootstrap::snapshot::{StartupCredentials, StartupCredentialsPlan},
    bootstrap::storage::StorageReference,
};
use ekdys_storage::{Context, DataKey, Limits, SealedKey, Store};
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use std::os::{fd::OwnedFd, unix::fs::MetadataExt};
use zeroize::{Zeroize, Zeroizing};

#[path = "storage_selection.rs"]
mod storage_selection;

const STORAGE_STATE_ID: [u8; 16] = [0x32; 16];
const STORAGE_DEPLOYMENT: [u8; 16] = [0x52; 16];
const PROTECTED_STDOUT_BYTES: usize = 65_536;

const MANIFEST: &str = include_str!("../../../../tests/fixtures/plugins/storage-js/plugin.json");
const SOURCE: &str = include_str!("../../../../tests/fixtures/plugins/storage-js/plugin.js");
const STORE_ID: [u8; 16] = [0x69; 16];
const NAMESPACE: &str = "subject:storage-reference";
const RECORD: &str = "draft:reference";
const ORIGINAL: &[u8] = b"EKDYS_SERVICE_STORAGE_SYNTHETIC_ORIGINAL";
const UPDATED: &[u8] = b"EKDYS_SERVICE_STORAGE_SYNTHETIC_UPDATED";
const COPY_UPDATED: &[u8] = b"EKDYS_SERVICE_STORAGE_SYNTHETIC_COPY_UPDATED";
const DIVERGED_SOURCE: &[u8] = b"EKDYS_SERVICE_STORAGE_SYNTHETIC_SOURCE_CHANGE";
const DIVERGED_TARGET: &[u8] = b"EKDYS_SERVICE_STORAGE_SYNTHETIC_TARGET_CHANGE";

#[derive(Debug, Eq, PartialEq)]
struct Identity {
    sha256: String,
    device: u64,
    inode: u64,
    mode: u32,
    links: u64,
    bytes: u64,
    modified: (i64, i64),
}

fn identity(path: &Path) -> Identity {
    let metadata = fs::symlink_metadata(path).unwrap();
    assert!(metadata.is_file());
    Identity {
        sha256: hex(digest(&SHA256, &fs::read(path).unwrap()).as_ref()),
        device: metadata.dev(),
        inode: metadata.ino(),
        mode: metadata.mode(),
        links: metadata.nlink(),
        bytes: metadata.len(),
        modified: (metadata.mtime(), metadata.mtime_nsec()),
    }
}

fn assert_no_secrets(bytes: &[u8], roots: &[&[u8; 32]]) {
    for value in [
        ORIGINAL,
        UPDATED,
        COPY_UPDATED,
        DIVERGED_SOURCE,
        DIVERGED_TARGET,
    ] {
        assert!(
            !bytes.windows(value.len()).any(|window| window == value),
            "service_storage_plaintext_visible"
        );
    }
    for root in roots {
        let mut incorrect = Zeroizing::new(**root);
        incorrect[0] ^= 1;
        for value in [root.as_slice(), incorrect.as_slice()] {
            let encoded = Zeroizing::new(hex(value));
            for secret in [value, encoded.as_bytes()] {
                assert!(
                    !bytes.windows(secret.len()).any(|window| window == secret),
                    "service_storage_secret_disclosed"
                );
            }
        }
    }
}

fn supply_root(bytes: &mut Zeroizing<Vec<u8>>, command: &[u8], root: &[u8; 32], correct: bool) {
    bytes.extend_from_slice(command);
    let mut supplied = Zeroizing::new(*root);
    if !correct {
        supplied[0] ^= 1;
    }
    bytes.extend_from_slice(supplied.as_slice());
}

fn assert_encrypted_database(directory: &Path, plugin: &str, roots: &[&[u8; 32]]) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert!(metadata.is_file());
        assert_eq!(metadata.mode() & 0o777, 0o600);
        assert_eq!(metadata.nlink(), 1);
        assert!(metadata.len() <= 16 * 1024 * 1024);
        assert!(matches!(
            path.file_name().unwrap().to_str().unwrap(),
            "records.db" | "records.db-wal" | "records.db-shm"
        ));
        let bytes = fs::read(path).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3\0"));
        assert_no_secrets(&bytes, roots);
        for value in [plugin.as_bytes(), NAMESPACE.as_bytes()] {
            assert!(
                !bytes.windows(value.len()).any(|window| window == value),
                "service_storage_context_visible"
            );
        }
    }
}

struct CopyTarget {
    root: Zeroizing<[u8; 32]>,
    sealed: SealedKey,
    reference: PathBuf,
    reference_hash: String,
    database: PathBuf,
}

impl CopyTarget {
    fn new(fixture: &Fixture) -> Self {
        Self::for_context(fixture, &fixture.context)
    }

    fn for_context(fixture: &Fixture, context: &Context) -> Self {
        for name in ["copy-custody", "copy-database"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(fixture.startup.0.join(name))
                .unwrap();
        }
        let mut root = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(root.as_mut()).unwrap();
        let sealed = SealedKey::generate(Zeroizing::new(*root), context, 1).unwrap();
        let reference = serde_json::json!({
            "database":"../copy-database/records.db",
            "storeId":hex(context.store_id()),
            "namespace":context.namespace(),
            "maxRecords":context.limits().max_records(),
            "maxBytes":context.limits().max_bytes(),
            "epoch":1,
            "sealedKey":hex(sealed.as_bytes()),
        })
        .to_string();
        fixture
            .startup
            .write("copy-custody/reference.json", reference.as_bytes(), 0o600);
        Self {
            root,
            sealed,
            reference: fixture.startup.0.join("copy-custody/reference.json"),
            reference_hash: configuration_hash(&reference),
            database: fixture.startup.0.join("copy-database/records.db"),
        }
    }

    fn key(&self, context: &Context) -> DataKey {
        SealedKey::open(
            self.sealed.as_bytes(),
            &self.sealed.hash(),
            Zeroizing::new(*self.root),
            context,
            1,
        )
        .unwrap()
    }

    fn supply(&self, bytes: &mut Zeroizing<Vec<u8>>, correct: bool) {
        supply_root(bytes, b"copy storage\n", &self.root, correct);
    }

    fn handoff(&self, bytes: &mut Zeroizing<Vec<u8>>, correct: bool) {
        supply_root(bytes, b"handoff storage\n", &self.root, correct);
    }
}

struct Fixture {
    startup: StartupDirectory,
    manifest: Manifest,
    context: Context,
    root: Zeroizing<[u8; 32]>,
    sealed: SealedKey,
    reference_hash: String,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self::without_database();
        let host = fixture.host(true);
        let mut store = Store::create(
            &fixture.database(),
            fixture.key(),
            fixture.context.clone(),
            &host,
        )
        .unwrap();
        assert_eq!(
            store
                .begin_write(
                    &host,
                    RECORD,
                    None,
                    ORIGINAL,
                    ekdys_storage::Compression::Disabled
                )
                .unwrap()
                .commit(&host),
            Ok(1)
        );
        store.close().unwrap();
        drop(store);
        fixture.assert_encrypted();
        fixture
    }

    fn without_database() -> Self {
        let mut startup = StartupDirectory::new();
        let manifest = Manifest::parse(MANIFEST).unwrap();
        let payload = serde_json::json!({
            "administrator":administrator(),
            "authorizationState":null,
            "authorization":[{
                "id":manifest.name,
                "packageHash":ekdys_package::package_sha256(MANIFEST, SOURCE).unwrap(),
                "capabilities":manifest.permissions.iter()
                    .map(|permission|permission.capability).collect::<Vec<_>>(),
            }],
            "subjects":[
                {"id":"subject:1","credentialHash":"a".repeat(64)},
                {"id":"subject:2","credentialHash":"b".repeat(64)},
            ],
        })
        .to_string();
        let (configuration, trusted_key) = signed_configuration(&payload);
        startup.1 = trusted_key;
        startup.2 = configuration_hash(&payload);
        startup.write("credentials.json", configuration.as_bytes(), 0o600);
        startup.write_checkpoint(startup.configuration_hash());
        startup.write("application/plugin.json", MANIFEST.as_bytes(), 0o600);
        startup.write("application/plugin.js", SOURCE.as_bytes(), 0o600);
        for name in ["custody", "database"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(startup.0.join(name))
                .unwrap();
        }
        let context = Context::new(
            STORE_ID,
            &manifest.name,
            NAMESPACE,
            Limits::new(4, 262_144).unwrap(),
        )
        .unwrap();
        let mut root = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(root.as_mut()).unwrap();
        let sealed = SealedKey::generate(Zeroizing::new(*root), &context, 1).unwrap();
        let reference = serde_json::json!({
            "database":"../database/records.db",
            "storeId":hex(&STORE_ID),
            "namespace":NAMESPACE,
            "maxRecords":context.limits().max_records(),
            "maxBytes":context.limits().max_bytes(),
            "epoch":1,
            "sealedKey":hex(sealed.as_bytes()),
        })
        .to_string();
        startup.write("custody/reference.json", reference.as_bytes(), 0o600);
        Self {
            startup,
            manifest,
            context,
            root,
            sealed,
            reference_hash: configuration_hash(&reference),
        }
    }

    fn database(&self) -> PathBuf {
        self.startup.0.join("database/records.db")
    }

    fn reference(&self) -> PathBuf {
        self.startup.0.join("custody/reference.json")
    }

    fn reference_with_database(
        &self,
        original: &Path,
        relative: &str,
        database: &Path,
    ) -> (PathBuf, String) {
        let mut reference = ekdys_core::parse_json(&fs::read_to_string(original).unwrap()).unwrap();
        reference["database"] = database.to_str().unwrap().into();
        let text = reference.to_string();
        self.startup.write(relative, text.as_bytes(), 0o600);
        (self.startup.0.join(relative), configuration_hash(&text))
    }

    fn key(&self) -> DataKey {
        SealedKey::open(
            self.sealed.as_bytes(),
            &self.sealed.hash(),
            Zeroizing::new(*self.root),
            &self.context,
            1,
        )
        .unwrap()
    }

    fn host(&self, approved: bool) -> Host {
        let mut host = Host::new().unwrap();
        host.install(self.manifest.clone()).unwrap();
        for permission in &self.manifest.permissions {
            if approved || permission.required {
                host.decide(
                    &self.manifest.name,
                    permission.capability,
                    Consent::Allow,
                    Duration::from_secs(30),
                )
                .unwrap();
            }
        }
        host.enable(&self.manifest.name).unwrap();
        host
    }

    fn deployment_identity(&self) -> Vec<(PathBuf, Identity)> {
        [
            self.startup.0.join("certificate.pem"),
            self.startup.0.join("private-key.pem"),
            self.startup.0.join("credentials.json"),
            self.startup.checkpoint_path(),
            self.reference(),
        ]
        .into_iter()
        .map(|path| {
            let state = identity(&path);
            (path, state)
        })
        .collect()
    }

    fn assert_encrypted(&self) {
        assert_encrypted_database(
            &self.startup.0.join("database"),
            &self.manifest.name,
            &[&self.root],
        );
    }

    fn command(&self) -> Command {
        self.command_for(&self.reference(), &self.reference_hash, None)
    }

    fn command_for(
        &self,
        reference: &Path,
        reference_hash: &str,
        copy: Option<&CopyTarget>,
    ) -> Command {
        let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
            .expect("feature storage CLI tests require an explicit real EKDYS_STORAGE_TEST_WORKER");
        assert!(
            Path::new(&worker).is_file(),
            "real storage test worker is missing"
        );
        self.command_with_references(Some((reference, reference_hash)), copy, Path::new(&worker))
    }

    fn command_with_references(
        &self,
        source: Option<(&Path, &str)>,
        copy: Option<&CopyTarget>,
        worker: &Path,
    ) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command.arg("--serve");
        if let Some((reference, hash)) = source {
            command.arg("--storage").arg(reference).arg(hash);
        }
        if let Some(copy) = copy {
            command
                .arg("--storage-copy")
                .arg(&copy.reference)
                .arg(&copy.reference_hash);
        }
        command
            .arg(self.startup.0.join("certificate.pem"))
            .arg(self.startup.0.join("private-key.pem"))
            .arg(self.startup.0.join("credentials.json"))
            .arg(self.startup.checkpoint_path())
            .arg(self.startup.trusted_key())
            .arg(self.startup.configuration_hash())
            .arg(worker)
            .arg(self.startup.0.join("application"))
            .env("EKDYS_SERVER_PORT", "0");
        command
    }

    fn run(&self, bytes: &[u8], socket_input: bool) -> Output {
        self.run_command(self.command(), bytes, socket_input)
    }

    fn run_command(&self, mut command: Command, bytes: &[u8], socket_input: bool) -> Output {
        let writer = if socket_input {
            let (reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
            command.stdin(Stdio::from(OwnedFd::from(reader)));
            Some(Box::new(writer) as Box<dyn Write>)
        } else {
            command.stdin(Stdio::piped());
            None
        };
        let mut owner =
            ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        let mut input = writer.unwrap_or_else(|| Box::new(owner.take_stdin().unwrap()));
        let deadline = Instant::now() + Duration::from_secs(5);
        let authenticated = authenticate_fixture(&self.startup, &mut owner, &mut input, deadline);
        let written = input.write_all(bytes);
        drop(input);
        let (output, timed_out) = owner.finish_at(deadline).unwrap();
        authenticated.unwrap();
        if let Err(error) = written {
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
        assert!(
            !timed_out,
            "storage service exceeded its original five-second budget"
        );
        for output in [&output.stdout, &output.stderr] {
            assert_no_secrets(output, &[&self.root]);
        }
        output
    }

    fn reject_copy_startup(&self, command: Command, target: &CopyTarget, error: &str) -> Output {
        self.startup.reset_worker_markers();
        let deployment = self.deployment_identity();
        let source = identity(&self.database());
        let reference = identity(&target.reference);
        let output = self.run_command(command, b"yes\nquit\n", false);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stderr, format!("{error}\n").as_bytes());
        let stdout = std::str::from_utf8(&output.stdout).unwrap();
        assert!(!stdout.contains("storage_root_required"));
        assert!(!stdout.contains("ready localhost:"));
        assert!(!self.startup.0.join("worker-started").try_exists().unwrap());
        assert!(!target.database.try_exists().unwrap());
        assert_eq!(self.deployment_identity(), deployment);
        assert_eq!(identity(&self.database()), source);
        assert_eq!(identity(&target.reference), reference);
        for bytes in [&output.stdout, &output.stderr] {
            assert_no_secrets(bytes, &[&self.root, &target.root]);
        }
        output
    }

    fn supply(&self, bytes: &mut Zeroizing<Vec<u8>>, command: &[u8], correct: bool) {
        supply_root(bytes, command, &self.root, correct);
    }

    fn verify_original_then_update(&self) {
        // Every service process has terminated. A new original storage owner
        // must acquire the released database lease and make fresh decisions.
        let mut host = self.host(false);
        let mut store =
            Store::open(&self.database(), self.key(), self.context.clone(), &host).unwrap();
        assert_eq!(
            store.begin_read(&host, RECORD).err(),
            Some("permission_denied")
        );
        for capability in [
            Capability::AppHandle,
            Capability::StorageRead,
            Capability::StorageWrite,
        ] {
            host.decide(
                &self.manifest.name,
                capability,
                Consent::Allow,
                Duration::from_secs(30),
            )
            .unwrap();
        }
        let original = store
            .begin_read(&host, RECORD)
            .unwrap()
            .finish(&host)
            .unwrap()
            .unwrap();
        assert_eq!(original.revision, 1);
        assert!(
            original.value.as_slice() == ORIGINAL,
            "service changed the original record"
        );
        assert_eq!(
            store
                .begin_write(
                    &host,
                    RECORD,
                    Some(2),
                    UPDATED,
                    ekdys_storage::Compression::Disabled
                )
                .err(),
            Some("storage_revision_conflict")
        );
        assert_eq!(
            store
                .begin_write(
                    &host,
                    RECORD,
                    Some(1),
                    UPDATED,
                    ekdys_storage::Compression::Disabled
                )
                .unwrap()
                .commit(&host),
            Ok(2)
        );
        store.close().unwrap();
        drop(store);
        let mut store =
            Store::open(&self.database(), self.key(), self.context.clone(), &host).unwrap();
        let updated = store
            .begin_read(&host, RECORD)
            .unwrap()
            .finish(&host)
            .unwrap()
            .unwrap();
        assert_eq!(updated.revision, 2);
        assert!(
            updated.value.as_slice() == UPDATED,
            "trusted CAS update was not retained"
        );
        store.close().unwrap();
        drop(store);
        self.assert_encrypted();
    }
}

// Re-enabling the application runs one initialization. Its execution counters
// are cumulative, while the application, authorization and storage state recover.
fn assert_reenabled_status(before: &serde_json::Value, after: &serde_json::Value) {
    let old = &before["execution"];
    let new = &after["execution"];
    let total = old["total_us"].as_u64().unwrap();
    let next = new["total_us"].as_u64().unwrap();
    let elapsed = next.checked_sub(total).expect("cumulative execution time");
    let mut expected = before.clone();
    expected["execution"] = serde_json::json!({
        "count": old["count"].as_u64().unwrap() + 1,
        "total_us": total + elapsed,
        "max_us": old["max_us"].as_u64().unwrap().max(elapsed),
    });
    assert_eq!(after, &expected);
}

fn service_statuses(output: &Output) -> Vec<serde_json::Value> {
    startup_messages(&output.stdout)
        .iter()
        .filter(|line| line.starts_with('{'))
        .map(|line| ekdys_core::parse_json(line).unwrap())
        .collect()
}

fn reference_arguments(fixture: &Fixture, mode: &str, reference: &Path) -> Vec<OsString> {
    vec![
        mode.into(),
        reference.as_os_str().to_owned(),
        "../database/records.db".into(),
        hex(fixture.context.store_id()).into(),
        fixture.manifest.name.clone().into(),
        fixture.context.namespace().into(),
        fixture.context.limits().max_records().to_string().into(),
        fixture.context.limits().max_bytes().to_string().into(),
        "1".into(),
    ]
}

fn run_reference_command(
    fixture: &Fixture,
    arguments: &[OsString],
    input: Option<&[u8]>,
    stdout: OutputMode,
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .args(arguments)
        .env_remove("EKDYS_SERVER_PORT")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut owner = ChildOwner::spawn(command, stdout, OutputMode::Capture).unwrap();
    if let Some(bytes) = input {
        let mut writer = owner.take_stdin().unwrap();
        if let Err(error) = writer.write_all(bytes) {
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
    }
    let (output, timed_out) = owner.finish(Duration::from_secs(5)).unwrap();
    assert!(
        !timed_out,
        "storage reference command exceeded its deadline"
    );
    for bytes in [&output.stdout, &output.stderr] {
        assert_no_secrets(bytes, &[&fixture.root]);
    }
    output
}

#[test]
fn prepared_reference_confirms_lost_output_then_creates_and_reopens_with_fresh_authorization() {
    let fixture = Fixture::without_database();
    // The normal fixture's existing reference remains an independent deployment
    // input. Only the product CLI prepares the selected reference in this journey.
    let deployment = fixture.deployment_identity();
    let directory = fixture.startup.0.join("prepared-custody");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let reference = directory.join("reference.json");
    let prepare = reference_arguments(&fixture, "--prepare-storage-reference", &reference);
    let confirm = reference_arguments(&fixture, "--confirm-storage-reference", &reference);

    let help = run_reference_command(
        &fixture,
        &["--help-storage".into()],
        None,
        OutputMode::Capture,
    );
    assert_eq!(help.status.code(), Some(0));
    assert!(help.stderr.is_empty());
    assert!(help.stdout.len() <= 1_024);
    assert!(
        std::str::from_utf8(&help.stdout)
            .unwrap()
            .contains("--prepare-storage-reference")
    );
    let missing = run_reference_command(
        &fixture,
        &prepare[..prepare.len() - 1],
        None,
        OutputMode::Capture,
    );
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stdout.is_empty());
    assert!(missing.stderr.starts_with(b"usage:"));
    assert!(!reference.try_exists().unwrap());

    // With no pipe at all, public mistakes must still be diagnosed before a
    // secret is requested. No reference or database may be reserved here.
    for (index, value, expected) in [
        (1, "reference.json/.", "storage_reference_invalid_target"),
        (2, "records.db/", "storage_reference_invalid_target"),
        (3, "ABCDEF", "invalid_storage_reference"),
        (4, "INVALID PLUGIN", "invalid_storage_reference"),
        (5, "invalid namespace", "invalid_storage_reference"),
        (6, "0", "invalid_storage_reference"),
        (7, "invalid", "invalid_storage_reference"),
        (8, "0", "storage_key_epoch_invalid"),
    ] {
        let mut invalid = prepare.clone();
        invalid[index] = value.into();
        let rejected = run_reference_command(&fixture, &invalid, None, OutputMode::Capture);
        assert_eq!(rejected.status.code(), Some(1));
        assert!(rejected.stdout.is_empty());
        assert_eq!(rejected.stderr, format!("{expected}\n").as_bytes());
        assert!(!reference.try_exists().unwrap());
        assert!(!fixture.database().try_exists().unwrap());
    }

    for length in [0, 31, 33] {
        let mut bytes = Zeroizing::new(fixture.root.to_vec());
        bytes.resize(length, 0);
        let output = run_reference_command(
            &fixture,
            &prepare,
            Some(bytes.as_slice()),
            OutputMode::Capture,
        );
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"invalid_authorization_key\n");
        assert!(!reference.try_exists().unwrap());
        assert!(!fixture.database().try_exists().unwrap());
    }
    let non_pipe = run_reference_command(&fixture, &prepare, None, OutputMode::Capture);
    assert_eq!(non_pipe.status.code(), Some(1));
    assert!(non_pipe.stdout.is_empty());
    assert_eq!(non_pipe.stderr, b"authorization_key_requires_pipe\n");
    assert!(!reference.try_exists().unwrap());

    let acknowledged_path = directory.join("acknowledged.json");
    let acknowledged_arguments =
        reference_arguments(&fixture, "--prepare-storage-reference", &acknowledged_path);
    let acknowledged = run_reference_command(
        &fixture,
        &acknowledged_arguments,
        Some(fixture.root.as_slice()),
        OutputMode::Capture,
    );
    assert_eq!(acknowledged.status.code(), Some(0));
    assert!(acknowledged.stderr.is_empty());
    let acknowledged_identity = identity(&acknowledged_path);
    assert_eq!(
        acknowledged.stdout,
        format!(
            "storage_reference_prepared {}\n",
            acknowledged_identity.sha256
        )
        .as_bytes()
    );
    assert!(!fixture.database().try_exists().unwrap());

    let lost = run_reference_command(
        &fixture,
        &prepare,
        Some(fixture.root.as_slice()),
        OutputMode::Disconnected,
    );
    assert_eq!(lost.status.code(), Some(1));
    assert!(lost.stdout.is_empty());
    assert_eq!(lost.stderr, b"storage_reference_unknown\n");
    let retained = identity(&reference);
    assert_eq!(retained.mode & 0o777, 0o600);
    assert_eq!(retained.links, 1);
    assert!(!fixture.database().try_exists().unwrap());
    let expected_hash = retained.sha256.clone();
    assert_no_secrets(&fs::read(&reference).unwrap(), &[&fixture.root]);

    // Preparation is create-only, including after output loss. A separate
    // authenticated confirmation must retain the actual original DEK envelope.
    let repeated = run_reference_command(
        &fixture,
        &prepare,
        Some(fixture.root.as_slice()),
        OutputMode::Capture,
    );
    assert_eq!(repeated.status.code(), Some(1));
    assert!(repeated.stdout.is_empty());
    assert_eq!(repeated.stderr, b"storage_reference_exists\n");
    assert_eq!(identity(&reference), retained);
    let mut wrong_root = Zeroizing::new(*fixture.root);
    wrong_root[0] ^= 1;
    let refused = run_reference_command(
        &fixture,
        &confirm,
        Some(wrong_root.as_slice()),
        OutputMode::Capture,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"storage_key_integrity\n");
    assert_eq!(identity(&reference), retained);
    let mut wrong_metadata = confirm.clone();
    wrong_metadata[5] = "subject:different-reference".into();
    let refused = run_reference_command(
        &fixture,
        &wrong_metadata,
        Some(fixture.root.as_slice()),
        OutputMode::Capture,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"storage_reference_mismatch\n");
    assert_eq!(identity(&reference), retained);
    let lost_confirmation = run_reference_command(
        &fixture,
        &confirm,
        Some(fixture.root.as_slice()),
        OutputMode::Disconnected,
    );
    assert_eq!(lost_confirmation.status.code(), Some(1));
    assert!(lost_confirmation.stdout.is_empty());
    assert_eq!(lost_confirmation.stderr, b"storage_reference_unknown\n");
    assert_eq!(identity(&reference), retained);
    let confirmed = run_reference_command(
        &fixture,
        &confirm,
        Some(fixture.root.as_slice()),
        OutputMode::Capture,
    );
    assert_eq!(confirmed.status.code(), Some(0));
    assert!(confirmed.stderr.is_empty());
    assert_eq!(
        confirmed.stdout,
        format!("storage_reference_confirmed {expected_hash}\n").as_bytes()
    );
    assert_eq!(identity(&reference), retained);
    assert_eq!(fixture.deployment_identity(), deployment);
    assert_eq!(
        fs::read_dir(fixture.database().parent().unwrap())
            .unwrap()
            .count(),
        0
    );

    // The external controller now retains this authenticated result as its
    // chosen input. Confirmation itself did not publish a global latest pin.
    let mut denied = Zeroizing::new(Vec::from(&b"yes\n"[..]));
    fixture.supply(&mut denied, b"create storage\n", true);
    denied.extend_from_slice(b"quit\n");
    let output = fixture.run_command(
        fixture.command_for(&reference, &expected_hash, None),
        &denied,
        false,
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        control_responses(&output),
        ["control_rejected permission_denied"]
    );
    assert!(!fixture.database().try_exists().unwrap());

    let mut accepted = Zeroizing::new(Vec::from(&b"yes\napprove storage write\nyes\n"[..]));
    fixture.supply(&mut accepted, b"create storage\n", true);
    accepted.extend_from_slice(b"quit\n");
    let output = fixture.run_command(
        fixture.command_for(&reference, &expected_hash, None),
        &accepted,
        false,
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(control_responses(&output), ["control_ok", "control_ok"]);
    assert!(fixture.database().is_file());
    assert_eq!(identity(&reference), retained);
    assert_eq!(fixture.deployment_identity(), deployment);

    let key = || {
        StorageReference::load(&reference, &expected_hash, &fixture.manifest.name)
            .unwrap()
            .unseal(Zeroizing::new(*fixture.root))
            .unwrap()
    };
    let mut host = fixture.host(false);
    let mut store =
        Store::open(&fixture.database(), key(), fixture.context.clone(), &host).unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                None,
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                None,
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(1)
    );
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    store.close().unwrap();
    drop(store);
    let database = identity(&fixture.database()).sha256;

    // Confirmation is also legal once the library has created the selected DB;
    // preparation of another reference must not generate a replacement DEK.
    let blocked_path = directory.join("replacement.json");
    let blocked = reference_arguments(&fixture, "--prepare-storage-reference", &blocked_path);
    let refused = run_reference_command(
        &fixture,
        &blocked,
        Some(fixture.root.as_slice()),
        OutputMode::Capture,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"storage_exists\n");
    assert!(!blocked_path.try_exists().unwrap());
    let confirmed_again = run_reference_command(
        &fixture,
        &confirm,
        Some(fixture.root.as_slice()),
        OutputMode::Capture,
    );
    assert_eq!(confirmed_again.status.code(), Some(0));
    assert_eq!(confirmed_again.stdout, confirmed.stdout);
    assert!(confirmed_again.stderr.is_empty());
    assert_eq!(identity(&reference), retained);
    assert_eq!(identity(&fixture.database()).sha256, database);

    let mut reopen = Zeroizing::new(Vec::from(&b"yes\nstatus\n"[..]));
    fixture.supply(&mut reopen, b"open storage\n", true);
    reopen.extend_from_slice(b"status\nquit\n");
    let output = fixture.run_command(
        fixture.command_for(&reference, &expected_hash, None),
        &reopen,
        false,
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(control_responses(&output), ["control_ok"]);
    let statuses = service_statuses(&output);
    assert_eq!(statuses.len(), 2);
    assert_eq!(statuses[0], statuses[1]);
    assert_eq!(identity(&fixture.database()).sha256, database);

    let mut host = fixture.host(false);
    let mut store =
        Store::open(&fixture.database(), key(), fixture.context.clone(), &host).unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageRead,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 1);
    assert!(record.value.as_slice() == ORIGINAL);
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(1),
                UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(1),
                UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(2)
    );
    store.close().unwrap();
    drop(store);
    let mut store =
        Store::open(&fixture.database(), key(), fixture.context.clone(), &host).unwrap();
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 2);
    assert!(record.value.as_slice() == UPDATED);
    store.close().unwrap();
    drop(store);
    fixture.assert_encrypted();
    assert_eq!(identity(&reference), retained);
    assert_eq!(fixture.deployment_identity(), deployment);
    assert_eq!(identity(&acknowledged_path), acknowledged_identity);
}

fn control_responses(output: &Output) -> Vec<String> {
    startup_messages(&output.stdout)
        .into_iter()
        .filter(|line| line.starts_with("control_ok") || line.starts_with("control_rejected "))
        .collect()
}

struct ProtectedSnapshot {
    path: PathBuf,
    hash: String,
}

struct ProtectedFixture {
    storage: Fixture,
    state: PathBuf,
    state_hash: String,
    state_revision: u64,
    authorization_key: Zeroizing<[u8; 32]>,
    wrapping_key: Zeroizing<[u8; 32]>,
}

impl ProtectedFixture {
    fn new() -> Self {
        let storage = Fixture::new();
        storage.verify_original_then_update();
        Self::from_storage(storage)
    }

    fn from_storage(mut storage: Fixture) -> Self {
        let envelope = ekdys_core::parse_json(
            &fs::read_to_string(storage.startup.0.join("credentials.json")).unwrap(),
        )
        .unwrap();
        let mut payload = ekdys_core::parse_json(envelope["payload"].as_str().unwrap()).unwrap();
        payload["authorizationState"] = hex(&STORAGE_STATE_ID).into();
        let payload = payload.to_string();
        let (configuration, root) = signed_configuration(&payload);
        storage.startup.1 = root;
        storage.startup.2 = configuration_hash(&payload);
        storage
            .startup
            .write("credentials.json", configuration.as_bytes(), 0o600);
        storage
            .startup
            .write_checkpoint(storage.startup.configuration_hash());
        for directory in [
            "authorization",
            "protected",
            "target-protected",
            "retained-decisions",
        ] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(storage.startup.0.join(directory))
                .unwrap();
        }
        let mut authorization_key = Zeroizing::new([0; 32]);
        let mut wrapping_key = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(authorization_key.as_mut())
            .unwrap();
        SystemRandom::new().fill(wrapping_key.as_mut()).unwrap();
        let trust = BootstrapTrust::from_hex(
            storage.startup.trusted_key(),
            storage.startup.configuration_hash(),
        )
        .unwrap();
        let configuration = BootstrapConfiguration::from_json(&configuration, &trust).unwrap();
        let key = AuthorizationKey::new(Zeroizing::new(*authorization_key));
        let binding = configuration.authorization_state_binding().unwrap();
        let state = storage.startup.0.join("authorization/current.enc");
        let initial = AuthorizationStateStore::initialize(&state, &key, &binding).unwrap();
        let mut owner = AuthorizationStateStore::load(&state, &initial, &key, &binding).unwrap();
        let unlocked = owner.prepare(false, &key).unwrap();
        let state_hash = unlocked.hash().to_owned();
        owner.commit(&unlocked, &key).unwrap();
        drop(owner);
        Self {
            storage,
            state,
            state_hash,
            state_revision: 2,
            authorization_key,
            wrapping_key,
        }
    }

    fn seal(&self, relative: &str, storage: Option<(&str, &[u8; 32])>) -> ProtectedSnapshot {
        let mut plan = StartupCredentialsPlan::from_hex(
            self.storage.startup.trusted_key(),
            self.storage.startup.configuration_hash(),
            &hex(&STORAGE_STATE_ID),
            &self.state_hash,
            &hex(&STORAGE_DEPLOYMENT),
        )
        .unwrap();
        if let Some((hash, _)) = storage {
            plan = plan.with_storage_reference(hash).unwrap();
        }
        let path = self.storage.startup.0.join(relative);
        let hash = plan
            .store(
                &path,
                &AuthorizationKey::new(Zeroizing::new(*self.wrapping_key)),
                Zeroizing::new(*self.authorization_key),
                storage.map(|(_, root)| Zeroizing::new(*root)),
            )
            .unwrap();
        ProtectedSnapshot { path, hash }
    }

    fn command(
        &self,
        snapshot: &ProtectedSnapshot,
        reference: &Path,
        copy: Option<&CopyTarget>,
        worker: &Path,
    ) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .arg("--serve")
            .arg("--storage-credentials")
            .arg(reference);
        if let Some(copy) = copy {
            command
                .arg("--storage-copy")
                .arg(&copy.reference)
                .arg(&copy.reference_hash);
        }
        command
            .arg("--startup-credentials")
            .arg(&snapshot.path)
            .arg(&snapshot.hash)
            .arg(hex(&STORAGE_DEPLOYMENT))
            .arg(&self.state)
            .arg(self.storage.startup.0.join("certificate.pem"))
            .arg(self.storage.startup.0.join("private-key.pem"))
            .arg(self.storage.startup.0.join("credentials.json"))
            .arg(self.storage.startup.checkpoint_path())
            .arg(worker)
            .arg(self.storage.startup.0.join("application"))
            .env("EKDYS_SERVER_PORT", "0");
        command
    }

    fn assert_no_secrets(&self, bytes: &[u8], target: &CopyTarget) {
        assert_no_secrets(
            bytes,
            &[
                &self.storage.root,
                &target.root,
                &self.authorization_key,
                &self.wrapping_key,
            ],
        );
    }

    fn seal_cli(&self, path: &Path, bytes: &[u8], target: &CopyTarget) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .arg("--seal-startup-credentials")
            .arg(path)
            .arg(hex(&STORAGE_DEPLOYMENT))
            .arg(self.storage.startup.trusted_key())
            .arg(self.storage.startup.configuration_hash())
            .arg(hex(&STORAGE_STATE_ID))
            .arg(&self.state_hash)
            .arg("--storage")
            .arg(&self.storage.reference_hash);
        let output = self.run_cli(command, bytes);
        for bytes in [&output.stdout, &output.stderr] {
            self.assert_no_secrets(bytes, target);
        }
        output
    }

    fn update_cli(&self, source: &ProtectedSnapshot, relative: &str) -> ProtectedSnapshot {
        self.update_cli_for_state(source, relative, &self.state_hash)
    }

    fn update_cli_for_state(
        &self,
        source: &ProtectedSnapshot,
        relative: &str,
        state_hash: &str,
    ) -> ProtectedSnapshot {
        let path = self.storage.startup.0.join(relative);
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .arg("--update-startup-expectations")
            .arg(&source.path)
            .arg(&source.hash)
            .arg(hex(&STORAGE_DEPLOYMENT))
            .arg(&path)
            .arg(self.storage.startup.configuration_hash())
            .arg(state_hash);
        let output = self.run_cli(command, self.wrapping_key.as_ref());
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        let retained = identity(&path);
        assert_eq!(retained.bytes, 608);
        assert_eq!(retained.mode & 0o777, 0o600);
        assert_eq!(retained.links, 1);
        assert_eq!(
            output.stdout,
            format!("startup_credentials_updated {}\n", retained.sha256).as_bytes()
        );
        for bytes in [&output.stdout, &output.stderr] {
            assert_no_secrets(
                bytes,
                &[
                    &self.storage.root,
                    &self.authorization_key,
                    &self.wrapping_key,
                ],
            );
        }
        ProtectedSnapshot {
            path,
            hash: retained.sha256,
        }
    }

    fn update_storage_arguments(
        &self,
        source: &ProtectedSnapshot,
        destination: &Path,
        target: &CopyTarget,
    ) -> Vec<OsString> {
        vec![
            "--update-startup-storage".into(),
            source.path.as_os_str().to_owned(),
            source.hash.clone().into(),
            hex(&STORAGE_DEPLOYMENT).into(),
            destination.as_os_str().to_owned(),
            self.storage.reference().into_os_string(),
            target.reference.as_os_str().to_owned(),
            target.reference_hash.clone().into(),
            self.storage.manifest.name.clone().into(),
        ]
    }

    fn storage_update_input(&self, root: &[u8; 32]) -> Zeroizing<[u8; 64]> {
        let mut input = Zeroizing::new([0; 64]);
        input[..32].copy_from_slice(self.wrapping_key.as_ref());
        input[32..].copy_from_slice(root);
        input
    }

    fn update_storage_cli(
        &self,
        source: &ProtectedSnapshot,
        relative: &str,
        target: &CopyTarget,
    ) -> ProtectedSnapshot {
        let path = self.storage.startup.0.join(relative);
        let arguments = self.update_storage_arguments(source, &path, target);
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command.args(arguments);
        let output = self.run_cli(command, self.storage_update_input(&target.root).as_ref());
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        let retained = identity(&path);
        assert_eq!(retained.bytes, 608);
        assert_eq!(retained.mode & 0o777, 0o600);
        assert_eq!(retained.links, 1);
        assert_eq!(
            output.stdout,
            format!("startup_storage_updated {}\n", retained.sha256).as_bytes()
        );
        for bytes in [&output.stdout, &output.stderr] {
            self.assert_no_secrets(bytes, target);
        }
        ProtectedSnapshot {
            path,
            hash: retained.sha256,
        }
    }

    fn publish_storage_cli(
        &self,
        current: &ProtectedSnapshot,
        candidate: &ProtectedSnapshot,
        target: &CopyTarget,
    ) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .arg("--publish-startup-storage")
            .arg(&current.path)
            .arg(&current.hash)
            .arg(&candidate.path)
            .arg(&candidate.hash)
            .arg(hex(&STORAGE_DEPLOYMENT))
            .arg(&self.state)
            .arg(self.storage.startup.0.join("credentials.json"))
            .arg(self.storage.startup.checkpoint_path());
        let output = self.run_cli(command, self.wrapping_key.as_ref());
        for bytes in [&output.stdout, &output.stderr] {
            self.assert_no_secrets(bytes, target);
        }
        output
    }

    fn run_cli(&self, command: Command, bytes: &[u8]) -> Output {
        self.run_cli_with_output(command, bytes, OutputMode::Capture)
    }

    fn run_cli_with_output(&self, command: Command, bytes: &[u8], stdout: OutputMode) -> Output {
        self.run_cli_input(command, Some(bytes), true, stdout)
    }

    fn run_cli_input(
        &self,
        mut command: Command,
        bytes: Option<&[u8]>,
        close: bool,
        stdout: OutputMode,
    ) -> Output {
        let arguments: Vec<_> = command.get_args().map(OsStr::to_os_string).collect();
        let prepared = bytes.map(|bytes| provider_input(&arguments, bytes));
        let bytes = prepared.as_deref().map(Vec::as_slice);
        let protected = provider_fixture::protected(&arguments);
        command = provider_fixture::command(command);
        command.stdin(if bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut owner = ChildOwner::spawn(
            command,
            if protected {
                OutputMode::Capture
            } else {
                stdout
            },
            OutputMode::Capture,
        )
        .unwrap();
        let mut input = owner.take_stdin();
        let deadline = Instant::now() + Duration::from_secs(5);
        let challenge = protected
            .then(|| provider_fixture::challenge(&mut owner, &mut 0, deadline))
            .flatten();
        let response = challenge
            .as_deref()
            .and_then(|challenge| bytes.map(|bytes| provider_fixture::sign(bytes, challenge)));
        if protected && matches!(stdout, OutputMode::Disconnected) {
            owner.disconnect_stdout();
        }
        let supplied = if protected {
            response.as_deref().map(Vec::as_slice)
        } else {
            bytes
        };
        if let Some(bytes) = supplied
            && let Err(error) = input.as_mut().unwrap().write_all(bytes)
        {
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
        if close {
            drop(input.take());
        }
        let (mut output, timed_out) = owner.finish_at(deadline).unwrap();
        drop(input);
        provider_fixture::remove_challenge(&mut output, challenge.as_deref());
        assert!(!timed_out);
        output
    }

    fn transfer_cli(
        &self,
        mode: &str,
        source: &ProtectedSnapshot,
        destination: &Path,
        first: &[u8; 32],
        second: &[u8; 32],
    ) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
        command
            .arg(mode)
            .arg(&source.path)
            .arg(&source.hash)
            .arg(hex(&STORAGE_DEPLOYMENT))
            .arg(destination);
        let mut bytes = Zeroizing::new([0; 64]);
        bytes[..32].copy_from_slice(first);
        bytes[32..].copy_from_slice(second);
        let output = self.run_cli(command, bytes.as_ref());
        for bytes in [&output.stdout, &output.stderr] {
            assert_no_secrets(
                bytes,
                &[
                    &self.storage.root,
                    &self.authorization_key,
                    &self.wrapping_key,
                    first,
                    second,
                ],
            );
        }
        output
    }

    fn reject(
        &self,
        mut command: Command,
        target: &CopyTarget,
        wrapping: bool,
        authenticate: bool,
        error: &str,
    ) {
        self.storage.startup.reset_worker_markers();
        let deployment = self.storage.deployment_identity();
        let state = identity(&self.state);
        let database = identity(&self.storage.database());
        let arguments: Vec<_> = command.get_args().map(OsStr::to_os_string).collect();
        let response = provider_input(&arguments, self.wrapping_key.as_slice());
        command = provider_fixture::command(command);
        command.stdin(Stdio::piped());
        let mut owner =
            ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
        let mut input = owner.take_stdin().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut offset = 0;
        if wrapping {
            assert_eq!(
                owner
                    .stdout_line_after(&mut offset, deadline)
                    .unwrap()
                    .unwrap(),
                b"startup_provider_required\n"
            );
            let challenge = owner
                .stdout_line_after(&mut offset, deadline)
                .unwrap()
                .unwrap();
            input
                .write_all(&provider_fixture::sign(&response, &challenge))
                .unwrap();
        }
        if authenticate {
            let challenge = owner
                .stdout_line_after(&mut offset, deadline)
                .unwrap()
                .unwrap();
            let request = fixture_challenge(&self.storage.startup, &challenge).unwrap();
            let proof =
                ekdys_server::authorization::control::sign_control(&ADMINISTRATOR_SEED, &request)
                    .unwrap();
            writeln!(input, "authenticate {}", proof.signature).unwrap();
        }
        drop(input);
        let (output, timed_out) = owner.finish_at(deadline).unwrap();
        assert!(!timed_out);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stderr, format!("{error}\n").as_bytes());
        let stdout = std::str::from_utf8(&output.stdout).unwrap();
        assert!(!stdout.contains("storage_provider_required"));
        assert!(!stdout.contains("storage_root_required"));
        assert!(!stdout.contains("ready localhost:"));
        assert!(
            !self
                .storage
                .startup
                .0
                .join("worker-started")
                .try_exists()
                .unwrap()
        );
        assert!(!target.database.try_exists().unwrap());
        assert_eq!(self.storage.deployment_identity(), deployment);
        assert_eq!(identity(&self.state), state);
        assert_eq!(identity(&self.storage.database()), database);
        for bytes in [&output.stdout, &output.stderr] {
            self.assert_no_secrets(bytes, target);
        }
    }
}

struct RetainedDecision {
    hash: String,
    revision: u64,
    ciphertext: String,
}

/// A synthetic external administrator retains every prospective encrypted
/// decision and independent hash on private disk before acknowledging commit.
/// It owns no service state, thread or storage grant.
struct ProtectedController<'a> {
    owner: ChildOwner,
    input: Option<std::process::ChildStdin>,
    offset: usize,
    deadline: Instant,
    snapshot_hash: String,
    fixture: &'a mut ProtectedFixture,
}

impl<'a> ProtectedController<'a> {
    fn start(fixture: &'a mut ProtectedFixture, command: Command) -> Self {
        let mut command = command;
        let arguments: Vec<_> = command.get_args().map(OsStr::to_os_string).collect();
        let source = arguments
            .iter()
            .position(|value| value == "--startup-credentials")
            .unwrap();
        let snapshot_hash = arguments[source + 2].to_str().unwrap().to_owned();
        let response = provider_input(&arguments, fixture.wrapping_key.as_slice());
        command = provider_fixture::command(command);
        command.stdin(Stdio::piped());
        let mut owner = ChildOwner::spawn_with_stdout_limit(
            command,
            OutputMode::Capture,
            OutputMode::Capture,
            PROTECTED_STDOUT_BYTES,
        )
        .unwrap();
        let input = owner.take_stdin().unwrap();
        let mut controller = Self {
            owner,
            input: Some(input),
            offset: 0,
            deadline: Instant::now() + Duration::from_secs(5),
            snapshot_hash,
            fixture,
        };
        controller.expect("startup_provider_required");
        controller.supply_provider(&response);
        let challenge = controller.line();
        let request = fixture_challenge(
            &controller.fixture.storage.startup,
            format!("{challenge}\n").as_bytes(),
        )
        .unwrap();
        let proof =
            ekdys_server::authorization::control::sign_control(&ADMINISTRATOR_SEED, &request)
                .unwrap();
        controller.write(&format!("authenticate {}", proof.signature));
        controller.expect("control_authenticated");
        assert!(controller.line().starts_with("ready localhost:"));
        controller
    }

    fn line(&mut self) -> String {
        let bytes = self
            .owner
            .stdout_line_after(&mut self.offset, self.deadline)
            .unwrap()
            .expect("protected service ended before its expected response");
        String::from_utf8(bytes)
            .unwrap()
            .trim_end_matches('\n')
            .to_owned()
    }

    fn expect(&mut self, expected: &str) {
        assert_eq!(self.line(), expected);
    }

    fn write(&mut self, command: &str) {
        writeln!(self.input.as_mut().unwrap(), "{command}").unwrap();
    }

    fn command(&mut self, command: &str, expected: &str) {
        self.write(command);
        self.expect(expected);
    }

    fn supply_provider(&mut self, template: &[u8]) -> Zeroizing<Vec<u8>> {
        let challenge = self.line();
        let response = provider_fixture::sign(template, format!("{challenge}\n").as_bytes());
        self.input.as_mut().unwrap().write_all(&response).unwrap();
        response
    }

    fn supply(
        &mut self,
        command: &str,
        key: &[u8; 32],
        protected: bool,
        expected: &str,
    ) -> Zeroizing<Vec<u8>> {
        self.write(command);
        self.expect(if protected {
            "storage_provider_required"
        } else {
            "storage_root_required"
        });
        let supplied = if protected {
            let response = provider_response(2, 1, &STORAGE_DEPLOYMENT, &self.snapshot_hash, key);
            self.supply_provider(response.as_ref())
        } else {
            self.input.as_mut().unwrap().write_all(key).unwrap();
            Zeroizing::new(Vec::new())
        };
        self.expect(expected);
        supplied
    }

    fn provider(
        &mut self,
        purpose: u8,
        status: u8,
        deployment: &[u8; 16],
        hash: &str,
        expected: &str,
    ) {
        self.write("unlock storage");
        self.expect("storage_provider_required");
        let response = provider_response(
            purpose,
            status,
            deployment,
            hash,
            &self.fixture.wrapping_key,
        );
        self.supply_provider(response.as_ref());
        self.expect(expected);
    }

    fn source(&mut self, command: &str, correct: bool, expected: &str) -> Zeroizing<Vec<u8>> {
        let mut key = Zeroizing::new(*self.fixture.wrapping_key);
        if !correct {
            key[0] ^= 1;
        }
        self.supply(command, &key, true, expected)
    }

    fn persist(&mut self, command: &str, approval: bool) {
        let decision = self.prepare(command, approval);
        self.write(&format!("commit authorization {}", decision.hash));
        self.expect("control_ok");
        self.fixture.state_hash = decision.hash;
        self.fixture.state_revision = decision.revision;
    }

    fn prepare(&mut self, command: &str, approval: bool) -> RetainedDecision {
        self.write(command);
        if approval {
            assert!(self.line().starts_with("consent "));
            self.write("yes");
        }
        let prepared = self.line();
        let fields: Vec<_> = prepared.split(' ').collect();
        assert_eq!(fields.len(), 5);
        assert_eq!(fields[0], "authorization_state_prepared");
        assert_eq!(fields[1], self.fixture.state_hash);
        assert_eq!(configuration_hash(fields[4]), fields[2]);
        let revision = fields[3].parse::<u64>().unwrap();
        assert_eq!(revision, self.fixture.state_revision + 1);
        assert_eq!(
            fields[4].len(),
            ekdys_server::authorization::state::CIPHERTEXT_CHARS
        );
        assert!(
            fields[4]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
        let directory = self.fixture.storage.startup.0.join("retained-decisions");
        let path = directory.join(format!("{}.json", fields[3]));
        let retained = serde_json::json!({"previousHash":fields[1], "hash":fields[2], "revision":revision, "ciphertext":fields[4]}).to_string();
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        file.write_all(retained.as_bytes()).unwrap();
        file.sync_all().unwrap();
        fs::File::open(directory).unwrap().sync_all().unwrap();
        RetainedDecision {
            hash: fields[2].to_owned(),
            revision,
            ciphertext: fields[4].to_owned(),
        }
    }

    fn status(&mut self) -> serde_json::Value {
        self.write("status");
        ekdys_core::parse_json(&self.line()).unwrap()
    }

    fn finish(mut self) -> Output {
        self.write("quit");
        drop(self.input.take());
        let (output, timed_out) = self.owner.finish_at(self.deadline).unwrap();
        assert!(
            !timed_out,
            "protected storage exceeded its original five-second budget"
        );
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        output
    }

    fn abandon(mut self) -> Output {
        drop(self.input.take());
        let (output, timed_out) = self.owner.finish_at(self.deadline).unwrap();
        assert!(
            !timed_out,
            "unconfirmed protected storage exceeded its original five-second budget"
        );
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stderr, b"authorization_state_unconfirmed\n");
        output
    }
}

#[test]
fn protected_state_recovery_uses_a_retained_unacknowledged_decision_before_fresh_storage_access() {
    let mut fixture = ProtectedFixture::new();
    let snapshot = fixture.seal(
        "protected/initial.enc",
        Some((&fixture.storage.reference_hash, &fixture.storage.root)),
    );
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .expect("protected state recovery requires the real worker");
    assert!(Path::new(&worker).is_file());
    let old_hash = fixture.state_hash.clone();
    let old_revision = fixture.state_revision;
    let state_before = identity(&fixture.state);
    let snapshot_before = identity(&snapshot.path);
    let deployment = fixture.storage.deployment_identity();
    let database_before = identity(&fixture.storage.database()).sha256;
    let reference_before = identity(&fixture.storage.reference());
    let command = fixture.command(
        &snapshot,
        &fixture.storage.reference(),
        None,
        Path::new(&worker),
    );
    let mut controller = ProtectedController::start(&mut fixture, command);
    let decision = controller.prepare("approve app", true);
    let prospective = controller.fixture.update_cli_for_state(
        &snapshot,
        "target-protected/prospective.enc",
        &decision.hash,
    );
    let prospective_before = identity(&prospective.path);
    // The single external file owner has synchronized both inputs, then loses
    // its control pipe before ACK. Preparing either input does not commit state.
    let abandoned = controller.abandon();
    assert_eq!(fixture.state_hash, old_hash);
    assert_eq!(fixture.state_revision, old_revision);
    assert_eq!(identity(&fixture.state), state_before);
    assert_eq!(identity(&snapshot.path), snapshot_before);
    assert_eq!(identity(&fixture.storage.reference()), reference_before);
    let command = fixture.command(
        &prospective,
        &fixture.storage.reference(),
        None,
        Path::new(&worker),
    );
    let refused = fixture.run_cli(command, fixture.wrapping_key.as_ref());
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(refused.stdout, b"startup_provider_required\n");
    assert_eq!(refused.stderr, b"authorization_state_mismatch\n");
    assert_eq!(identity(&fixture.state), state_before);

    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg("--recover-authorization-state")
        .arg("--startup-credentials")
        .arg(&prospective.path)
        .arg(&prospective.hash)
        .arg(hex(&STORAGE_DEPLOYMENT))
        .arg(&fixture.state)
        .arg(fixture.storage.startup.0.join("credentials.json"))
        .arg(fixture.storage.startup.checkpoint_path())
        .arg(&old_hash);
    let mut input = Zeroizing::new(Vec::with_capacity(32 + decision.ciphertext.len()));
    input.extend_from_slice(fixture.wrapping_key.as_ref());
    input.extend_from_slice(decision.ciphertext.as_bytes());
    // State recovery must succeed even when the database belongs to another
    // owner. It may not acquire the Store lease or couple the two lifetimes.
    let database_directory = fs::File::open(fixture.storage.database().parent().unwrap()).unwrap();
    database_directory.lock().unwrap();
    let recovered = fixture.run_cli(command, &input);
    drop(database_directory);
    assert_eq!(recovered.status.code(), Some(0));
    assert_eq!(
        recovered.stdout,
        format!("authorization_state_recovered {}\n", decision.hash).as_bytes()
    );
    assert!(recovered.stderr.is_empty());
    assert_eq!(identity(&fixture.state).sha256, decision.hash);
    assert_eq!(identity(&prospective.path), prospective_before);
    assert_eq!(identity(&snapshot.path), snapshot_before);
    assert_eq!(identity(&fixture.storage.reference()), reference_before);
    assert_eq!(fixture.storage.deployment_identity(), deployment);
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        database_before
    );
    fixture.state_hash = decision.hash;
    fixture.state_revision = decision.revision;

    // Recovery accepted the embedded storage selection without opening its
    // database. A fresh process still needs its administrator and every grant.
    let command = fixture.command(
        &prospective,
        &fixture.storage.reference(),
        None,
        Path::new(&worker),
    );
    let mut controller = ProtectedController::start(&mut fixture, command);
    let initial = controller.status();
    assert_eq!(initial["application"]["state"], "installed");
    controller.command("start app", "control_rejected permission_denied");
    controller.source("open storage", true, "control_ok");
    assert_eq!(controller.status(), initial);
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    controller.persist("lock authorization", false);
    controller.persist("unlock authorization", false);
    controller.source("unlock storage", true, "control_ok");
    assert_eq!(controller.status()["application"]["state"], "disabled");
    controller.command("start app", "control_rejected permission_denied");
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    let restarted = controller.finish();
    assert_eq!(identity(&prospective.path), prospective_before);
    assert_eq!(identity(&snapshot.path), snapshot_before);
    assert_eq!(identity(&fixture.storage.reference()), reference_before);
    assert_eq!(fixture.storage.deployment_identity(), deployment);
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        database_before
    );
    for output in [&abandoned, &refused, &recovered, &restarted] {
        for bytes in [&output.stdout, &output.stderr] {
            assert_no_secrets(
                bytes,
                &[
                    &fixture.storage.root,
                    &fixture.authorization_key,
                    &fixture.wrapping_key,
                ],
            );
        }
    }
    for path in [&fixture.state, &snapshot.path, &prospective.path] {
        assert_no_secrets(
            &fs::read(path).unwrap(),
            &[
                &fixture.storage.root,
                &fixture.authorization_key,
                &fixture.wrapping_key,
            ],
        );
    }
}

#[test]
fn protected_creation_requires_the_snapshot_key_and_fresh_persisted_write_consent() {
    let mut fixture = ProtectedFixture::from_storage(Fixture::without_database());
    fs::File::open(fixture.storage.reference())
        .unwrap()
        .sync_all()
        .unwrap();
    fs::File::open(fixture.storage.reference().parent().unwrap())
        .unwrap()
        .sync_all()
        .unwrap();
    let snapshot = fixture.seal(
        "protected/create.enc",
        Some((&fixture.storage.reference_hash, &fixture.storage.root)),
    );
    let deployment = fixture.storage.deployment_identity();
    let snapshot_before = identity(&snapshot.path);
    let root = Zeroizing::new(*fixture.storage.root);
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .expect("protected creation requires the real worker");
    assert!(Path::new(&worker).is_file());
    let command = fixture.command(
        &snapshot,
        &fixture.storage.reference(),
        None,
        Path::new(&worker),
    );
    let mut controller = ProtectedController::start(&mut fixture, command);
    controller.source(
        "create storage",
        false,
        "control_rejected startup_credentials_integrity",
    );
    controller.supply(
        "create storage",
        &root,
        true,
        "control_rejected startup_credentials_integrity",
    );
    controller.source("create storage", true, "control_rejected plugin_disabled");
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.source("create storage", true, "control_rejected permission_denied");
    assert!(!controller.fixture.storage.database().try_exists().unwrap());
    assert_eq!(
        fs::read_dir(controller.fixture.storage.database().parent().unwrap())
            .unwrap()
            .count(),
        0
    );
    controller.persist("approve storage write", true);
    controller.source("create storage", true, "control_ok");
    controller.source("create storage", true, "control_rejected storage_attached");
    let output = controller.finish();
    assert_eq!(fixture.storage.deployment_identity(), deployment);
    assert_eq!(identity(&snapshot.path), snapshot_before);
    for bytes in [
        &output.stdout,
        &output.stderr,
        &fs::read(&snapshot.path).unwrap(),
    ] {
        assert_no_secrets(
            bytes,
            &[
                &fixture.storage.root,
                &fixture.authorization_key,
                &fixture.wrapping_key,
            ],
        );
    }
    assert_encrypted_database(
        &fixture.storage.startup.0.join("database"),
        &fixture.storage.manifest.name,
        &[
            &fixture.storage.root,
            &fixture.authorization_key,
            &fixture.wrapping_key,
        ],
    );

    // A persisted administrator decision does not become this new Host's
    // grant. Correct decryption alone cannot read even the empty created store.
    let mut host = fixture.storage.host(false);
    let mut store = Store::open(
        &fixture.storage.database(),
        fixture.storage.key(),
        fixture.storage.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.storage.manifest.name,
        Capability::StorageRead,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert!(
        store
            .begin_read(&host, RECORD)
            .unwrap()
            .finish(&host)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                None,
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.storage.manifest.name,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                None,
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(1)
    );
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 1);
    assert!(record.value.as_slice() == ORIGINAL);
    store.close().unwrap();
    drop(store);
    fixture.storage.assert_encrypted();
}

#[test]
fn protected_storage_credentials_reauthenticate_without_raw_root_fallback_and_recover_after_handoff()
 {
    let mut fixture = ProtectedFixture::new();
    let target = CopyTarget::new(&fixture.storage);
    let snapshot = fixture.seal(
        "protected/startup.enc",
        Some((&fixture.storage.reference_hash, &fixture.storage.root)),
    );
    let deployment = fixture.storage.deployment_identity();
    let source_before = identity(&fixture.storage.database()).sha256;
    let reference_before = identity(&target.reference);
    let snapshot_before = identity(&snapshot.path);
    let prospective =
        fixture.update_storage_cli(&snapshot, "target-protected/prospective.enc", &target);
    let prospective_before = identity(&prospective.path);
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .expect("protected storage tests require the real worker");
    assert!(Path::new(&worker).is_file());
    let command = fixture.command(
        &snapshot,
        &fixture.storage.reference(),
        Some(&target),
        Path::new(&worker),
    );
    // The independent provider persists only an encrypted record. Store consumes
    // its supplied wrapping-root copy; this synthetic fixture retains its own
    // copy for negative tests and does not claim complete root destruction.
    let provider_directory = fixture.storage.startup.0.join("key-provider");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&provider_directory)
        .unwrap();
    let provider_path = provider_directory.join("source.enc");
    let provider_master = AuthorizationKey::new(Zeroizing::new([0x8b; 32]));
    let caller_seed = Zeroizing::new([0x9e; 32]);
    let caller_key = {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        hex(Ed25519KeyPair::from_seed_unchecked(caller_seed.as_ref())
            .unwrap()
            .public_key()
            .as_ref())
    };
    let provider_plan = ekdys_server::provider::record::ProviderRecordPlan::from_hex(
        &hex(&STORAGE_DEPLOYMENT),
        &snapshot.hash,
        "storage",
        &caller_key,
    )
    .unwrap();
    let provider_receipt = provider_plan
        .store(
            &provider_path,
            &provider_master,
            Zeroizing::new(provider_fixture::PROVIDER_SEED),
            Zeroizing::new(*fixture.wrapping_key),
        )
        .unwrap();
    assert_eq!(
        provider_receipt.provider_public_key,
        provider_fixture::public_key()
    );
    let provider_before = identity(&provider_path);
    let authorize_provider = |record_hash: &str, request: &[u8; 112]| {
        use ekdys_server::provider::record::{ProviderCallPlan, ProviderCallPolicy};
        let pending =
            ProviderCallPlan::from_hex(record_hash, &hex(&STORAGE_DEPLOYMENT), &caller_key)?
                .challenge(request)?;
        let proof = ProviderCallPolicy::from_hex(
            record_hash,
            &hex(&STORAGE_DEPLOYMENT),
            &snapshot.hash,
            "storage",
        )?
        .authorize(Zeroizing::new(*caller_seed), pending.challenge())?;
        pending.authorize(&proof)
    };
    let probe = ekdys_server::bootstrap::provider::StartupKeyRequest::from_hex(
        ekdys_server::bootstrap::provider::StartupKeyPurpose::Storage,
        &snapshot.hash,
        &hex(&STORAGE_DEPLOYMENT),
        ekdys_server::bootstrap::provider::StartupProviderTrust::from_hex(
            &provider_receipt.provider_public_key,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        ekdys_server::provider::record::respond(
            &provider_path,
            &AuthorizationKey::new(Zeroizing::new([0x8c; 32])),
            authorize_provider(&provider_receipt.record_hash, &probe.encode()).unwrap(),
        )
        .err(),
        Some("provider_record_integrity")
    );
    assert_eq!(identity(&provider_path), provider_before);
    let source_root = Zeroizing::new(*fixture.storage.root);
    let mut controller = ProtectedController::start(&mut fixture, command);
    let initial = controller.status();
    assert_eq!(initial["application"]["state"], "installed");
    let state_before = identity(&controller.fixture.state);
    let busy = controller
        .fixture
        .publish_storage_cli(&snapshot, &prospective, &target);
    assert_eq!(busy.status.code(), Some(1));
    assert!(busy.stdout.is_empty());
    assert_eq!(busy.stderr, b"authorization_state_busy\n");
    assert_eq!(identity(&snapshot.path), snapshot_before);
    assert_eq!(identity(&prospective.path), prospective_before);
    assert_eq!(identity(&controller.fixture.state), state_before);
    controller.source(
        "open storage",
        false,
        "control_rejected startup_credentials_integrity",
    );
    controller.supply(
        "open storage",
        &source_root,
        true,
        "control_rejected startup_credentials_integrity",
    );
    let previous_storage_response = controller.source("open storage", true, "control_ok");
    assert_eq!(
        controller.status(),
        initial,
        "opening a protected store granted a Host permission"
    );
    controller.command("start app", "control_rejected permission_denied");
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.supply(
        "copy storage",
        &target.root,
        false,
        "control_rejected permission_denied",
    );
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    controller.supply("copy storage", &target.root, false, "control_ok");
    controller.persist("lock authorization", false);
    assert_eq!(controller.status()["authorization_locked"], true);
    controller.persist("unlock authorization", false);
    let locked_status = controller.status();
    let locked_database = identity(&controller.fixture.storage.database());
    let locked_state = identity(&controller.fixture.state);
    // Cold locking removed storage and Host grants. A once-valid provider
    // response must not restore either capability during a fresh unlock.
    controller.write("unlock storage");
    controller.expect("storage_provider_required");
    let fresh_challenge = controller.line();
    let nonce = provider_fixture::nonce(format!("{fresh_challenge}\n").as_bytes());
    assert_ne!(&previous_storage_response[96..128], &nonce);
    controller
        .input
        .as_mut()
        .unwrap()
        .write_all(&previous_storage_response)
        .unwrap();
    controller.expect("control_rejected startup_provider_challenge");
    assert_eq!(controller.status(), locked_status);
    assert_eq!(
        identity(&controller.fixture.storage.database()),
        locked_database
    );
    assert_eq!(identity(&controller.fixture.state), locked_state);
    assert_eq!(identity(&snapshot.path), snapshot_before);
    let selected_hash = controller.snapshot_hash.clone();
    let other_hash = if selected_hash.starts_with('a') {
        "b".repeat(64)
    } else {
        "a".repeat(64)
    };
    // These are independently selected authenticated refusal policies, not an
    // inference from missing files or a failed master. They retain no supply root.
    use ekdys_server::provider::record::ProviderRefusal;
    for (name, refusal, code, error) in [
        (
            "locked",
            ProviderRefusal::Locked,
            2,
            "startup_provider_locked",
        ),
        (
            "missing",
            ProviderRefusal::Missing,
            3,
            "startup_provider_missing",
        ),
        (
            "unavailable",
            ProviderRefusal::Unavailable,
            4,
            "startup_provider_unavailable",
        ),
    ] {
        let path = provider_directory.join(format!("{name}.enc"));
        let receipt = provider_plan
            .store_refusal(
                &path,
                &provider_master,
                Zeroizing::new(provider_fixture::PROVIDER_SEED),
                refusal,
            )
            .unwrap();
        assert_eq!(
            receipt.provider_public_key,
            provider_receipt.provider_public_key
        );
        let refusal_before = identity(&path);
        controller.write("unlock storage");
        controller.expect("storage_provider_required");
        let request = controller.line();
        let request = provider_fixture::request(format!("{request}\n").as_bytes());
        let response = ekdys_server::provider::record::respond(
            &path,
            &provider_master,
            authorize_provider(&receipt.record_hash, &request).unwrap(),
        )
        .unwrap();
        assert_eq!(response[9], code);
        assert!(
            response[32..96] == [0; 64],
            "refusal response returned a pin or root"
        );
        controller
            .input
            .as_mut()
            .unwrap()
            .write_all(response.as_ref())
            .unwrap();
        controller.expect(&format!("control_rejected {error}"));
        assert_eq!(controller.status(), locked_status);
        assert_eq!(
            identity(&controller.fixture.storage.database()),
            locked_database
        );
        assert_eq!(identity(&controller.fixture.state), locked_state);
        assert_eq!(identity(&snapshot.path), snapshot_before);
        assert_eq!(identity(&path), refusal_before);
        // A valid signed refusal is just as single-use as a Ready response.
        controller.write("unlock storage");
        controller.expect("storage_provider_required");
        let request = controller.line();
        let nonce = provider_fixture::nonce(format!("{request}\n").as_bytes());
        assert_ne!(response[96..128], nonce);
        controller
            .input
            .as_mut()
            .unwrap()
            .write_all(response.as_ref())
            .unwrap();
        drop(response);
        controller.expect("control_rejected startup_provider_challenge");
        assert_eq!(controller.status(), locked_status);
        assert_eq!(
            identity(&controller.fixture.storage.database()),
            locked_database
        );
        assert_eq!(identity(&controller.fixture.state), locked_state);
        assert_eq!(identity(&snapshot.path), snapshot_before);
        assert_eq!(identity(&path), refusal_before);
    }
    for (purpose, status, deployment, hash, error) in [
        (
            1,
            1,
            STORAGE_DEPLOYMENT,
            selected_hash.as_str(),
            "startup_provider_purpose",
        ),
        (
            5,
            1,
            STORAGE_DEPLOYMENT,
            selected_hash.as_str(),
            "startup_provider_purpose",
        ),
        (
            2,
            1,
            [0x53; 16],
            selected_hash.as_str(),
            "startup_provider_deployment",
        ),
        (
            2,
            1,
            STORAGE_DEPLOYMENT,
            other_hash.as_str(),
            "startup_provider_mismatch",
        ),
    ] {
        controller.provider(
            purpose,
            status,
            &deployment,
            hash,
            &format!("control_rejected {error}"),
        );
        assert_eq!(controller.status(), locked_status);
        assert_eq!(
            identity(&controller.fixture.storage.database()),
            locked_database
        );
        assert_eq!(identity(&controller.fixture.state), locked_state);
        assert_eq!(identity(&snapshot.path), snapshot_before);
    }
    // Replace only the caller identity. The receiver independently keeps its
    // original response signer, while the wrapping root stays inside the
    // authenticated record; this operation is not supplied that root again.
    let replacement_directory = controller.fixture.storage.startup.0.join("new-provider");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&replacement_directory)
        .unwrap();
    let replacement_path = replacement_directory.join("record.enc");
    let replacement_seed = Zeroizing::new([0xa1; 32]);
    let replacement_caller = {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        hex(
            Ed25519KeyPair::from_seed_unchecked(replacement_seed.as_ref())
                .unwrap()
                .public_key()
                .as_ref(),
        )
    };
    let replacement_master = Zeroizing::new([0xa2; 32]);
    let replacement = ekdys_server::provider::record::ProviderIdentityPlan::from_hex(
        &provider_receipt.record_hash,
        &hex(&STORAGE_DEPLOYMENT),
        &replacement_caller,
    )
    .unwrap()
    .store(
        &provider_path,
        &provider_master,
        &replacement_path,
        replacement_master,
        Zeroizing::new(provider_fixture::PROVIDER_SEED),
    )
    .unwrap();
    assert_eq!(
        replacement.provider_public_key,
        provider_receipt.provider_public_key
    );
    assert_ne!(replacement.record_hash, provider_receipt.record_hash);
    assert_eq!(identity(&provider_path), provider_before);
    let replacement_before = identity(&replacement_path);
    let replacement_master = AuthorizationKey::new(Zeroizing::new([0xa2; 32]));

    controller.write("unlock storage");
    controller.expect("storage_provider_required");
    let provider_request = controller.line();
    let provider_request = provider_fixture::request(format!("{provider_request}\n").as_bytes());
    assert_eq!(
        ekdys_server::provider::record::respond(
            &replacement_path,
            &replacement_master,
            authorize_provider(&replacement.record_hash, &provider_request).unwrap(),
        )
        .err(),
        Some("provider_record_caller_denied")
    );
    // The production Rust controller supervises a real fetch process. It binds
    // the exact Host request before proving the new caller and releases the
    // signed response only after strict EOF, successful exit and child reap.
    let process = ekdys_server::provider::process::ProviderProcessPlan::from_hex(
        Path::new(env!("CARGO_BIN_EXE_ekdys-key-provider")),
        &replacement_path,
        &replacement.record_hash,
        &hex(&STORAGE_DEPLOYMENT),
        &snapshot.hash,
        "storage",
        &replacement_caller,
    )
    .unwrap();
    let supplied = process
        .exchange(
            &provider_request,
            replacement_seed,
            Zeroizing::new([0xa2; 32]),
            controller.deadline,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
    controller
        .input
        .as_mut()
        .unwrap()
        .write_all(supplied.as_ref())
        .unwrap();
    drop(supplied);
    controller.expect("control_ok");
    assert_eq!(identity(&provider_path), provider_before);
    assert_eq!(identity(&replacement_path), replacement_before);
    controller.command("start app", "control_rejected permission_denied");
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    controller.supply("handoff storage", &target.root, false, "control_ok");
    controller.supply(
        "handoff storage",
        &target.root,
        false,
        "control_rejected storage_unavailable",
    );
    controller.source(
        "unlock storage",
        true,
        "control_rejected storage_unavailable",
    );
    controller.source("open storage", true, "control_rejected storage_attached");
    let source_output = controller.finish();
    assert_eq!(identity(&fixture.storage.database()).sha256, source_before);
    assert_eq!(identity(&snapshot.path), snapshot_before);

    // Carry the acknowledged expectations forward, then replace the selected
    // reference using only the wrapper and new target root. The authorization
    // key and old source root are not supplied to either CLI operation.
    fs::DirBuilder::new()
        .mode(0o700)
        .create(fixture.storage.startup.0.join("current-protected"))
        .unwrap();
    let current = fixture.update_cli(&snapshot, "current-protected/startup.enc");
    let current_before = identity(&current.path);
    let source_directory = fs::File::open(fixture.storage.database().parent().unwrap()).unwrap();
    let target_directory = fs::File::open(target.database.parent().unwrap()).unwrap();
    source_directory.lock().unwrap();
    target_directory.lock().unwrap();
    let target_candidate =
        fixture.update_storage_cli(&current, "target-protected/startup.enc", &target);
    assert_eq!(identity(&current.path), current_before);
    assert_eq!(identity(&snapshot.path), snapshot_before);
    let candidate_before = identity(&target_candidate.path);
    let publication = fixture.publish_storage_cli(&snapshot, &target_candidate, &target);
    drop(target_directory);
    drop(source_directory);
    assert_eq!(publication.status.code(), Some(0));
    assert!(publication.stderr.is_empty());
    assert_eq!(
        publication.stdout,
        format!("startup_storage_published {}\n", target_candidate.hash).as_bytes()
    );
    let target_snapshot = ProtectedSnapshot {
        path: snapshot.path.clone(),
        hash: target_candidate.hash.clone(),
    };
    assert_eq!(identity(&current.path), current_before);
    assert_eq!(
        identity(&target_snapshot.path).sha256,
        candidate_before.sha256
    );
    assert_eq!(identity(&target_candidate.path), candidate_before);
    let target_snapshot_before = identity(&target_snapshot.path);
    let target_before = identity(&target.database).sha256;
    let command = fixture.command(
        &target_snapshot,
        &target.reference,
        None,
        Path::new(&worker),
    );
    let mut controller = ProtectedController::start(&mut fixture, command);
    let initial = controller.status();
    assert_eq!(initial["application"]["state"], "installed");
    controller.source("open storage", true, "control_ok");
    assert_eq!(controller.status(), initial);
    controller.command("start app", "control_rejected permission_denied");
    controller.command(
        "handoff storage",
        "control_rejected storage_copy_reference_required",
    );
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("lock authorization", false);
    controller.persist("unlock authorization", false);
    controller.source("unlock storage", true, "control_ok");
    assert_eq!(controller.status()["application"]["state"], "disabled");
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    let target_output = controller.finish();
    assert_eq!(identity(&target.database).sha256, target_before);
    assert_eq!(identity(&target_snapshot.path), target_snapshot_before);
    assert_eq!(identity(&target_candidate.path), candidate_before);
    assert_eq!(fixture.storage.deployment_identity(), deployment);
    assert_eq!(identity(&target.reference), reference_before);

    // A fresh original Rust owner still needs fresh decisions. The copied
    // revision is retained, and only the target receives this new CAS update.
    let wrapping_key = AuthorizationKey::new(Zeroizing::new(*fixture.wrapping_key));
    let (_, _, _, _, unlock) = StartupCredentials::load(
        &target_snapshot.path,
        &target_snapshot.hash,
        &hex(&STORAGE_DEPLOYMENT),
        &wrapping_key,
    )
    .unwrap()
    .into_parts();
    let unlock = unlock.unwrap();
    let reference = StorageReference::load(
        &target.reference,
        &target.reference_hash,
        &fixture.storage.manifest.name,
    )
    .unwrap();
    let mut host = fixture.storage.host(false);
    let mut store = Store::open(
        &target.database,
        reference
            .unseal_credentials(&unlock, &wrapping_key)
            .unwrap(),
        fixture.storage.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        host.decide(
            &fixture.storage.manifest.name,
            capability,
            Consent::Allow,
            Duration::from_secs(30),
        )
        .unwrap();
    }
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 2);
    assert!(
        record.value.as_slice() == UPDATED,
        "protected handoff changed copied data"
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(2),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(3)
    );
    store.close().unwrap();
    drop(store);
    let mut store = Store::open(
        &target.database,
        reference
            .unseal_credentials(&unlock, &wrapping_key)
            .unwrap(),
        fixture.storage.context.clone(),
        &host,
    )
    .unwrap();
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 3);
    assert!(record.value.as_slice() == COPY_UPDATED);
    store.close().unwrap();
    drop(store);
    let mut source = Store::open(
        &fixture.storage.database(),
        fixture.storage.key(),
        fixture.storage.context.clone(),
        &host,
    )
    .unwrap();
    let record = source
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 2);
    assert!(record.value.as_slice() == UPDATED);
    source.close().unwrap();
    drop(source);
    assert_eq!(identity(&fixture.storage.database()).sha256, source_before);
    for output in [&source_output, &target_output] {
        for bytes in [&output.stdout, &output.stderr] {
            fixture.assert_no_secrets(bytes, &target);
            assert_no_secrets(bytes, &[&[0xa1; 32], &[0xa2; 32]]);
        }
    }
    for directory in ["database", "copy-database"] {
        assert_encrypted_database(
            &fixture.storage.startup.0.join(directory),
            &fixture.storage.manifest.name,
            &[
                &fixture.storage.root,
                &target.root,
                &fixture.authorization_key,
                &fixture.wrapping_key,
            ],
        );
    }
    for (path, _) in &deployment {
        fixture.assert_no_secrets(&fs::read(path).unwrap(), &target);
    }
    for path in [
        &fixture.state,
        &snapshot.path,
        &current.path,
        &target_candidate.path,
        &prospective.path,
        &target.reference,
    ] {
        fixture.assert_no_secrets(&fs::read(path).unwrap(), &target);
    }
    for entry in fs::read_dir(fixture.storage.startup.0.join("retained-decisions")).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(fs::symlink_metadata(&path).unwrap().mode() & 0o777, 0o600);
        fixture.assert_no_secrets(&fs::read(path).unwrap(), &target);
    }
}

#[test]
fn independent_recovery_restores_real_storage_after_the_original_wrapping_key_is_cleared() {
    let mut fixture = ProtectedFixture::new();
    let initial = fixture.seal(
        "protected/initial.enc",
        Some((&fixture.storage.reference_hash, &fixture.storage.root)),
    );
    let worker = std::env::var_os("EKDYS_STORAGE_TEST_WORKER")
        .expect("protected storage tests require the real worker");
    assert!(Path::new(&worker).is_file());
    let deployment = fixture.storage.deployment_identity();
    let database_before = identity(&fixture.storage.database()).sha256;
    let reference_before = identity(&fixture.storage.reference());
    let command = fixture.command(
        &initial,
        &fixture.storage.reference(),
        None,
        Path::new(&worker),
    );
    let mut original = ProtectedController::start(&mut fixture, command);
    original.source("open storage", true, "control_ok");
    original.persist("approve app", true);
    original.command("start app", "control_ok");
    original.persist("approve storage read", true);
    original.persist("approve storage write", true);
    let original_output = original.finish();
    for bytes in [&original_output.stdout, &original_output.stderr] {
        assert_no_secrets(
            bytes,
            &[
                &fixture.storage.root,
                &fixture.authorization_key,
                &fixture.wrapping_key,
            ],
        );
    }

    for directory in ["selected", "recovery", "restored", "updated"] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(fixture.storage.startup.0.join(directory))
            .unwrap();
    }
    // The state owner has acknowledged these decisions. Carry its selected
    // expectation forward with only the original snapshot and wrapping key;
    // the authorization key and storage root are not supplied again.
    let initial_before = identity(&initial.path);
    let state_selected = identity(&fixture.state);
    let selected = fixture.update_cli(&initial, "selected/startup.enc");
    let selected_before = identity(&selected.path);
    assert_eq!(identity(&initial.path), initial_before);
    assert_eq!(identity(&fixture.state), state_selected);
    let mut recovery_key = Zeroizing::new([0; 32]);
    let mut replacement_key = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(recovery_key.as_mut()).unwrap();
    SystemRandom::new().fill(replacement_key.as_mut()).unwrap();
    let recovery_path = fixture.storage.startup.0.join("recovery/startup.enc");
    let refused = fixture.transfer_cli(
        "--prepare-startup-recovery",
        &selected,
        &recovery_path,
        &fixture.wrapping_key,
        &fixture.storage.root,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"startup_credentials_key_reuse\n");
    assert!(!recovery_path.exists());
    let prepared = fixture.transfer_cli(
        "--prepare-startup-recovery",
        &selected,
        &recovery_path,
        &fixture.wrapping_key,
        &recovery_key,
    );
    assert_eq!(prepared.status.code(), Some(0));
    assert!(prepared.stderr.is_empty());
    let recovery_before = identity(&recovery_path);
    assert_eq!(recovery_before.bytes, 608);
    assert_eq!(recovery_before.mode & 0o777, 0o600);
    assert_eq!(recovery_before.links, 1);
    assert_eq!(
        prepared.stdout,
        format!("startup_recovery_prepared {}\n", recovery_before.sha256).as_bytes()
    );
    let recovery = ProtectedSnapshot {
        path: recovery_path,
        hash: recovery_before.sha256.clone(),
    };
    assert_eq!(identity(&selected.path), selected_before);
    for path in [&initial.path, &selected.path, &recovery.path] {
        assert_no_secrets(
            &fs::read(path).unwrap(),
            &[
                &fixture.storage.root,
                &fixture.authorization_key,
                &fixture.wrapping_key,
                &recovery_key,
            ],
        );
    }

    // The old wrapping-key slot is overwritten, and this synthetic controller
    // retains no explicit copy. Recovery receives only its independent root
    // and the replacement wrapping key.
    fixture.wrapping_key.zeroize();
    assert!(fixture.wrapping_key.iter().all(|byte| *byte == 0));
    let destination = fixture.storage.startup.0.join("restored/startup.enc");
    let mut incorrect_key = Zeroizing::new(*recovery_key);
    incorrect_key[0] ^= 1;
    let refused = fixture.transfer_cli(
        "--recover-startup-credentials",
        &recovery,
        &destination,
        &incorrect_key,
        &replacement_key,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"startup_credentials_integrity\n");
    assert!(!destination.exists());
    let mut incorrect_pin = recovery.hash.clone();
    incorrect_pin.replace_range(
        ..1,
        if incorrect_pin.starts_with('a') {
            "b"
        } else {
            "a"
        },
    );
    let incorrect = ProtectedSnapshot {
        path: recovery.path.clone(),
        hash: incorrect_pin,
    };
    let refused = fixture.transfer_cli(
        "--recover-startup-credentials",
        &incorrect,
        &destination,
        &recovery_key,
        &replacement_key,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"startup_credentials_mismatch\n");
    assert!(!destination.exists());
    assert_eq!(identity(&selected.path), selected_before);
    assert_eq!(identity(&recovery.path), recovery_before);
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        database_before
    );
    let refused = fixture.transfer_cli(
        "--recover-startup-credentials",
        &recovery,
        &destination,
        &recovery_key,
        &fixture.storage.root,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(refused.stderr, b"startup_credentials_key_reuse\n");
    assert!(!destination.exists());
    let restored = fixture.transfer_cli(
        "--recover-startup-credentials",
        &recovery,
        &destination,
        &recovery_key,
        &replacement_key,
    );
    assert_eq!(restored.status.code(), Some(0));
    assert!(restored.stderr.is_empty());
    let restored_before = identity(&destination);
    assert_eq!(
        restored.stdout,
        format!("startup_credentials_recovered {}\n", restored_before.sha256).as_bytes()
    );
    let restored = ProtectedSnapshot {
        path: destination,
        hash: restored_before.sha256.clone(),
    };
    fixture
        .wrapping_key
        .copy_from_slice(replacement_key.as_ref());
    let command = fixture.command(
        &restored,
        &fixture.storage.reference(),
        None,
        Path::new(&worker),
    );
    let mut controller = ProtectedController::start(&mut fixture, command);
    let initial_status = controller.status();
    assert_eq!(initial_status["application"]["state"], "installed");
    controller.command("start app", "control_rejected permission_denied");
    controller.source("open storage", true, "control_ok");
    assert_eq!(controller.status(), initial_status);
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    controller.persist("lock authorization", false);
    controller.persist("unlock authorization", false);
    controller.source("unlock storage", true, "control_ok");
    assert_eq!(controller.status()["application"]["state"], "disabled");
    controller.command("start app", "control_rejected permission_denied");
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    let recovered_output = controller.finish();
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        database_before
    );
    assert_eq!(identity(&fixture.storage.reference()), reference_before);
    assert_eq!(fixture.storage.deployment_identity(), deployment);
    assert_eq!(identity(&selected.path), selected_before);
    assert_eq!(identity(&recovery.path), recovery_before);
    assert_eq!(identity(&restored.path), restored_before);

    // Recovering old expectations cannot roll back the newer authorization
    // state committed above. This failure precedes administrator/worker/start.
    fixture.storage.startup.reset_worker_markers();
    let state_after = identity(&fixture.state);
    let confirmed_old = fixture.transfer_cli(
        "--recover-startup-credentials",
        &recovery,
        &restored.path,
        &recovery_key,
        &replacement_key,
    );
    assert_eq!(confirmed_old.status.code(), Some(0));
    assert!(confirmed_old.stderr.is_empty());
    assert_eq!(
        confirmed_old.stdout,
        format!("startup_credentials_recovered {}\n", restored.hash).as_bytes()
    );
    assert_eq!(identity(&restored.path), restored_before);
    assert_eq!(identity(&fixture.state), state_after);
    let command = fixture.command(
        &restored,
        &fixture.storage.reference(),
        None,
        Path::new(&worker),
    );
    let stale = fixture.run_cli(command, fixture.wrapping_key.as_ref());
    assert_eq!(stale.status.code(), Some(1));
    assert_eq!(stale.stdout, b"startup_provider_required\n");
    assert_eq!(stale.stderr, b"authorization_state_mismatch\n");
    assert!(!fixture.storage.startup.0.join("worker-started").exists());
    assert_eq!(identity(&fixture.state), state_after);
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        database_before
    );

    // A recovered normal snapshot can retain the externally acknowledged
    // successor expectation without exporting or resupplying either inner key.
    // This changes no current state and does not restore any runtime grant.
    let updated = fixture.update_cli(&restored, "updated/startup.enc");
    let updated_before = identity(&updated.path);
    assert_eq!(identity(&fixture.state), state_after);
    assert_eq!(identity(&restored.path), restored_before);
    assert_eq!(identity(&recovery.path), recovery_before);
    let command = fixture.command(
        &updated,
        &fixture.storage.reference(),
        None,
        Path::new(&worker),
    );
    let mut controller = ProtectedController::start(&mut fixture, command);
    let initial_status = controller.status();
    assert_eq!(initial_status["application"]["state"], "installed");
    controller.command("start app", "control_rejected permission_denied");
    controller.source("open storage", true, "control_ok");
    assert_eq!(controller.status(), initial_status);
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    controller.persist("lock authorization", false);
    controller.persist("unlock authorization", false);
    controller.source("unlock storage", true, "control_ok");
    assert_eq!(controller.status()["application"]["state"], "disabled");
    controller.command("start app", "control_rejected permission_denied");
    controller.persist("approve app", true);
    controller.command("start app", "control_ok");
    controller.persist("approve storage read", true);
    controller.persist("approve storage write", true);
    let updated_output = controller.finish();
    assert_eq!(identity(&updated.path), updated_before);
    assert_eq!(identity(&restored.path), restored_before);
    assert_eq!(identity(&recovery.path), recovery_before);
    assert_eq!(identity(&selected.path), selected_before);
    assert_eq!(identity(&fixture.storage.reference()), reference_before);
    assert_eq!(fixture.storage.deployment_identity(), deployment);
    assert_eq!(
        identity(&fixture.storage.database()).sha256,
        database_before
    );

    // The successor supplies the same key through its authenticated reference,
    // with no raw root or data-key getter. A new Host must approve it again.
    let wrapping_key = AuthorizationKey::new(Zeroizing::new(*fixture.wrapping_key));
    let (_, _, _, _, unlock) = StartupCredentials::load(
        &updated.path,
        &updated.hash,
        &hex(&STORAGE_DEPLOYMENT),
        &wrapping_key,
    )
    .unwrap()
    .into_parts();
    let unlock = unlock.unwrap();
    let reference = StorageReference::load(
        &fixture.storage.reference(),
        &fixture.storage.reference_hash,
        &fixture.storage.manifest.name,
    )
    .unwrap();
    let mut host = fixture.storage.host(false);
    let mut store = Store::open(
        &fixture.storage.database(),
        reference
            .unseal_credentials(&unlock, &wrapping_key)
            .unwrap(),
        fixture.storage.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        host.decide(
            &fixture.storage.manifest.name,
            capability,
            Consent::Allow,
            Duration::from_secs(30),
        )
        .unwrap();
    }
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 2);
    assert!(record.value.as_slice() == UPDATED);
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(2),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(3)
    );
    store.close().unwrap();
    drop(store);
    let mut store = Store::open(
        &fixture.storage.database(),
        reference
            .unseal_credentials(&unlock, &wrapping_key)
            .unwrap(),
        fixture.storage.context.clone(),
        &host,
    )
    .unwrap();
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 3);
    assert!(record.value.as_slice() == COPY_UPDATED);
    store.close().unwrap();
    drop(store);
    for bytes in [
        &recovered_output.stdout,
        &recovered_output.stderr,
        &stale.stdout,
        &stale.stderr,
        &updated_output.stdout,
        &updated_output.stderr,
    ] {
        assert_no_secrets(
            bytes,
            &[
                &fixture.storage.root,
                &fixture.authorization_key,
                &fixture.wrapping_key,
                &recovery_key,
            ],
        );
    }
    for path in [
        &fixture.state,
        &selected.path,
        &recovery.path,
        &restored.path,
        &updated.path,
    ] {
        assert_no_secrets(
            &fs::read(path).unwrap(),
            &[
                &fixture.storage.root,
                &fixture.authorization_key,
                &fixture.wrapping_key,
                &recovery_key,
            ],
        );
    }
    assert_encrypted_database(
        &fixture.storage.startup.0.join("database"),
        &fixture.storage.manifest.name,
        &[
            &fixture.storage.root,
            &fixture.authorization_key,
            &fixture.wrapping_key,
            &recovery_key,
        ],
    );
}

#[test]
fn protected_storage_rejects_wrong_embedded_pin_missing_credentials_and_mixed_key_sources_before_workers()
 {
    let fixture = ProtectedFixture::new();
    let target = CopyTarget::new(&fixture.storage);
    // The actual CLI consumes exactly wrap + authorization key + storage root.
    // Retrying the same retained payload confirms it without a file rewrite.
    let mut input = Zeroizing::new(Vec::with_capacity(97));
    input.extend_from_slice(fixture.wrapping_key.as_slice());
    input.extend_from_slice(fixture.authorization_key.as_slice());
    input.extend_from_slice(fixture.storage.root.as_slice());
    let cli = fixture.storage.startup.0.join("protected/cli.enc");
    let sealed = fixture.seal_cli(&cli, &input, &target);
    assert_eq!(sealed.status.code(), Some(0));
    assert!(sealed.stderr.is_empty());
    let cli_before = identity(&cli);
    assert_eq!(
        sealed.stdout,
        format!("startup_credentials_sealed {}\n", cli_before.sha256).as_bytes()
    );
    let confirmed = fixture.seal_cli(&cli, &input, &target);
    assert_eq!(confirmed.status.code(), Some(0));
    assert_eq!(confirmed.stdout, sealed.stdout);
    assert!(confirmed.stderr.is_empty());
    assert_eq!(identity(&cli), cli_before);
    let short = Zeroizing::new(input[..95].to_vec());
    input.push(0);
    for (name, bytes) in [
        ("short.enc", short.as_slice()),
        ("long.enc", input.as_slice()),
    ] {
        let path = fixture.storage.startup.0.join("protected").join(name);
        let rejected = fixture.seal_cli(&path, bytes, &target);
        assert_eq!(rejected.status.code(), Some(1));
        assert!(rejected.stdout.is_empty());
        assert_eq!(rejected.stderr, b"invalid_authorization_key\n");
        assert!(!path.try_exists().unwrap());
    }
    fixture.assert_no_secrets(&fs::read(&cli).unwrap(), &target);
    let correct = fixture.seal(
        "protected/current.enc",
        Some((&fixture.storage.reference_hash, &fixture.storage.root)),
    );
    let mut different_pin = fixture.storage.reference_hash.clone();
    different_pin.replace_range(
        ..1,
        if different_pin.starts_with('a') {
            "b"
        } else {
            "a"
        },
    );
    let wrong_pin = fixture.seal(
        "protected/wrong-pin.enc",
        Some((&different_pin, &fixture.storage.root)),
    );
    let absent = fixture.seal("protected/no-storage.enc", None);
    let snapshots = [&correct, &wrong_pin, &absent]
        .map(|snapshot| (snapshot.path.clone(), identity(&snapshot.path)));
    let worker = fixture.storage.startup.0.join("worker");
    fixture.reject(
        fixture.command(
            &wrong_pin,
            &fixture.storage.reference(),
            Some(&target),
            &worker,
        ),
        &target,
        true,
        true,
        "storage_reference_mismatch",
    );
    fixture.reject(
        fixture.command(
            &absent,
            &fixture.storage.reference(),
            Some(&target),
            &worker,
        ),
        &target,
        true,
        false,
        "startup_credentials_storage_required",
    );
    let protected = fixture.command(
        &correct,
        &fixture.storage.reference(),
        Some(&target),
        &worker,
    );
    let mut arguments: Vec<_> = protected.get_args().map(OsStr::to_os_string).collect();
    arguments[1] = "--storage".into();
    arguments.insert(3, fixture.storage.reference_hash.clone().into());
    let mut mixed = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    mixed.args(arguments).env("EKDYS_SERVER_PORT", "0");
    fixture.reject(
        mixed,
        &target,
        true,
        false,
        "unexpected_startup_credentials_storage",
    );

    let supplied = fixture.storage.command_with_references(
        Some((
            &fixture.storage.reference(),
            &fixture.storage.reference_hash,
        )),
        Some(&target),
        &worker,
    );
    let mut arguments: Vec<_> = supplied.get_args().map(OsStr::to_os_string).collect();
    arguments[1] = "--storage-credentials".into();
    arguments.remove(3);
    let mut mixed = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    mixed.args(arguments).env("EKDYS_SERVER_PORT", "0");
    fixture.reject(
        mixed,
        &target,
        false,
        false,
        "startup_credentials_storage_required",
    );
    for (path, before) in snapshots {
        assert_eq!(identity(&path), before);
    }
}

#[test]
fn actual_service_rejects_a_validly_sealed_different_copy_context_before_key_supply() {
    let fixture = Fixture::new();
    let different = Context::new(
        STORE_ID,
        &fixture.manifest.name,
        "subject:copy-other",
        fixture.context.limits(),
    )
    .unwrap();
    let target = CopyTarget::for_context(&fixture, &different);
    // Both the whole-file pin and the target's own envelope are valid. Refusal
    // must follow its different trusted namespace, not corrupt test input.
    drop(target.key(&different));
    fixture.reject_copy_startup(
        fixture.command_with_references(
            Some((&fixture.reference(), &fixture.reference_hash)),
            Some(&target),
            &fixture.startup.0.join("worker"),
        ),
        &target,
        "storage_key_context_failed",
    );
}

#[test]
fn actual_service_rejects_every_shared_source_or_copy_directory_before_starting_owners() {
    // All six pairs among source reference/database and target
    // reference/database are distinct ownership boundaries. Alternate path
    // spellings below resolve to the same directory identity.
    for (source_reference_directory, target_reference_directory, target_database_directory) in [
        ("custody/../database", "copy-custody", "copy-database"),
        ("custody", "copy-custody/../copy-database", "copy-database"),
        ("custody", "copy-custody/../custody", "copy-database"),
        ("custody", "copy-custody", "copy-database/../custody"),
        ("custody", "copy-custody/../database", "copy-database"),
        ("custody", "copy-custody", "copy-database/../database"),
    ] {
        let fixture = Fixture::new();
        let mut target = CopyTarget::new(&fixture);
        let (source_reference, source_hash) = fixture.reference_with_database(
            &fixture.reference(),
            &format!("{source_reference_directory}/source-reference.json"),
            &fixture.database(),
        );
        target.database = fixture
            .startup
            .0
            .join(target_database_directory)
            .join("copied.db");
        let (reference, hash) = fixture.reference_with_database(
            &target.reference,
            &format!("{target_reference_directory}/copy-reference.json"),
            &target.database,
        );
        target.reference = reference;
        target.reference_hash = hash;
        let source_reference_identity = identity(&source_reference);
        fixture.reject_copy_startup(
            fixture.command_with_references(
                Some((&source_reference, &source_hash)),
                Some(&target),
                &fixture.startup.0.join("worker"),
            ),
            &target,
            "storage_reference_invalid_target",
        );
        assert_eq!(identity(&source_reference), source_reference_identity);
    }
}

#[test]
fn actual_service_requires_a_source_for_copy_before_authentication_or_file_loading() {
    let fixture = Fixture::new();
    let target = CopyTarget::new(&fixture);
    let output = fixture.reject_copy_startup(
        fixture.command_with_references(None, Some(&target), &fixture.startup.0.join("worker")),
        &target,
        "storage_reference_required",
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn actual_service_copies_and_hands_off_only_with_both_grants_then_new_owner_verifies_records() {
    let fixture = Fixture::new();
    // A copy must preserve an existing business revision, not recreate it as
    // revision one. This trusted CAS occurs before any service owns the source.
    fixture.verify_original_then_update();
    let target = CopyTarget::new(&fixture);
    let deployment_files = fixture.deployment_identity();
    let target_reference = identity(&target.reference);
    let original_database = identity(&fixture.database()).sha256;
    let run_copy_service = |bytes: &[u8], roots: usize| {
        let output = fixture.run_command(
            fixture.command_for(&fixture.reference(), &fixture.reference_hash, Some(&target)),
            bytes,
            false,
        );
        for bytes in [&output.stdout, &output.stderr] {
            assert_no_secrets(bytes, &[&fixture.root, &target.root]);
        }
        assert_eq!(
            output.status.code(),
            Some(0),
            "copy service stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        assert_eq!(
            startup_messages(&output.stdout)
                .iter()
                .filter(|line| *line == "storage_root_required")
                .count(),
            roots
        );
        output
    };

    // No grant and a read-only grant are both insufficient. End this owner
    // before inspecting the destination, so a later success cannot hide an
    // earlier accidental creation or partial write.
    let mut denied = Zeroizing::new(Vec::from(&b"yes\n"[..]));
    fixture.supply(&mut denied, b"open storage\n", true);
    target.supply(&mut denied, true);
    denied.extend_from_slice(b"approve storage read\nyes\n");
    target.supply(&mut denied, true);
    denied.extend_from_slice(b"quit\n");
    let output = run_copy_service(&denied, 3);
    assert_eq!(
        control_responses(&output),
        [
            "control_ok",
            "control_rejected permission_denied",
            "control_ok",
            "control_rejected permission_denied",
        ]
    );
    assert!(!target.database.try_exists().unwrap());
    assert_eq!(
        fs::read_dir(target.database.parent().unwrap())
            .unwrap()
            .count(),
        0
    );

    // A fresh owner has no inherited decisions. Write-only is also denied;
    // after both fresh decisions a wrong target root still cannot write.
    let mut wrong_root = Zeroizing::new(Vec::from(&b"yes\n"[..]));
    fixture.supply(&mut wrong_root, b"open storage\n", true);
    wrong_root.extend_from_slice(b"approve storage write\nyes\n");
    target.supply(&mut wrong_root, true);
    wrong_root.extend_from_slice(b"approve storage read\nyes\n");
    target.supply(&mut wrong_root, false);
    wrong_root.extend_from_slice(b"quit\n");
    let output = run_copy_service(&wrong_root, 3);
    assert_eq!(
        control_responses(&output),
        [
            "control_ok",
            "control_ok",
            "control_rejected permission_denied",
            "control_ok",
            "control_rejected storage_key_integrity",
        ]
    );
    assert!(!target.database.try_exists().unwrap());
    assert_eq!(
        fs::read_dir(target.database.parent().unwrap())
            .unwrap()
            .count(),
        0
    );
    assert_eq!(fixture.deployment_identity(), deployment_files);
    assert_eq!(identity(&target.reference), target_reference);
    assert_eq!(identity(&fixture.database()).sha256, original_database);

    let mut copied = Zeroizing::new(Vec::from(&b"yes\nstatus\n"[..]));
    fixture.supply(&mut copied, b"open storage\n", true);
    copied.extend_from_slice(b"approve storage read\nyes\napprove storage write\nyes\n");
    target.supply(&mut copied, true);
    copied.extend_from_slice(b"status\n");
    target.supply(&mut copied, true);
    copied.extend_from_slice(b"status\nrevoke storage read\n");
    target.handoff(&mut copied, true);
    copied.extend_from_slice(b"approve storage read\nyes\nrevoke storage write\n");
    target.handoff(&mut copied, true);
    copied.extend_from_slice(b"approve storage write\nyes\n");
    target.handoff(&mut copied, false);
    target.handoff(&mut copied, true);
    target.handoff(&mut copied, true);
    fixture.supply(&mut copied, b"unlock storage\n", true);
    fixture.supply(&mut copied, b"open storage\n", true);
    copied.extend_from_slice(b"status\nquit\n");
    let output = run_copy_service(&copied, 10);
    assert_eq!(
        control_responses(&output),
        [
            "control_ok",
            "control_ok",
            "control_ok",
            "control_ok",
            "control_rejected storage_exists",
            "control_ok",
            "control_rejected permission_denied",
            "control_ok",
            "control_ok",
            "control_rejected permission_denied",
            "control_ok",
            "control_rejected storage_key_integrity",
            "control_ok",
            "control_rejected storage_unavailable",
            "control_rejected storage_unavailable",
            "control_rejected storage_attached",
        ]
    );
    let statuses = service_statuses(&output);
    assert_eq!(statuses.len(), 4);
    assert_eq!(statuses[0], statuses[1]);
    assert_eq!(statuses[1], statuses[2]);
    assert_eq!(statuses[2], statuses[3]);
    let copied_database = identity(&target.database).sha256;
    assert_eq!(identity(&fixture.database()).sha256, original_database);

    // The target works as an independently supplied source in a new actual
    // service. It has no implicit further-copy reference or retained grants.
    let mut reopened = Zeroizing::new(Vec::from(&b"yes\nstatus\n"[..]));
    supply_root(&mut reopened, b"open storage\n", &target.root, true);
    reopened.extend_from_slice(b"copy storage\nhandoff storage\nstatus\nlock authorization\nunlock authorization\nstart app\n");
    supply_root(&mut reopened, b"unlock storage\n", &target.root, true);
    reopened.extend_from_slice(b"status\nstart app\napprove app\nyes\nstart app\napprove storage read\nyes\napprove storage write\nyes\nstatus\nquit\n");
    let output = fixture.run_command(
        fixture.command_for(&target.reference, &target.reference_hash, None),
        &reopened,
        false,
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    for bytes in [&output.stdout, &output.stderr] {
        assert_no_secrets(bytes, &[&fixture.root, &target.root]);
    }
    assert_eq!(
        control_responses(&output),
        [
            "control_ok",
            "control_rejected storage_copy_reference_required",
            "control_rejected storage_copy_reference_required",
            "control_ok",
            "control_ok",
            "control_rejected permission_denied",
            "control_ok",
            "control_rejected permission_denied",
            "control_ok",
            "control_ok",
            "control_ok",
            "control_ok",
        ]
    );
    let statuses = service_statuses(&output);
    assert_eq!(statuses.len(), 4);
    assert_eq!(statuses[0], statuses[1]);
    assert_eq!(statuses[2]["application"]["state"], "disabled");
    assert_eq!(statuses[2]["application"]["call_error"], "plugin_disabled");
    assert_reenabled_status(&statuses[0], &statuses[3]);
    assert_eq!(
        startup_messages(&output.stdout)
            .iter()
            .filter(|line| *line == "storage_root_required")
            .count(),
        2
    );
    assert_eq!(identity(&target.database).sha256, copied_database);

    // All actual services are gone. A new trusted Rust owner must obtain fresh
    // grants, observe the preserved revision, and perform its own normal CAS.
    let mut host = fixture.host(false);
    let mut store = Store::open(
        &target.database,
        target.key(&fixture.context),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageRead,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 2);
    assert!(record.value.as_slice() == UPDATED, "copied record changed");
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(2),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(1),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("storage_revision_conflict")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(2),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(3)
    );
    store.close().unwrap();
    drop(store);
    let mut store = Store::open(
        &target.database,
        target.key(&fixture.context),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 3);
    assert!(
        record.value.as_slice() == COPY_UPDATED,
        "copied CAS was not retained"
    );
    store.close().unwrap();
    drop(store);

    assert_eq!(
        Store::open(
            &target.database,
            fixture.key(),
            fixture.context.clone(),
            &host
        )
        .err(),
        Some("storage_integrity_failed")
    );
    assert_eq!(
        Store::open(
            &fixture.database(),
            target.key(&fixture.context),
            fixture.context.clone(),
            &host
        )
        .err(),
        Some("storage_integrity_failed")
    );
    let mut source = Store::open(
        &fixture.database(),
        fixture.key(),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    let record = source
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 2);
    assert!(
        record.value.as_slice() == UPDATED,
        "copy mutated its source"
    );
    source.close().unwrap();
    drop(source);
    assert_eq!(identity(&fixture.database()).sha256, original_database);
    assert_eq!(fixture.deployment_identity(), deployment_files);
    assert_eq!(identity(&target.reference), target_reference);
    for directory in ["database", "copy-database"] {
        assert_encrypted_database(
            &fixture.startup.0.join(directory),
            &fixture.manifest.name,
            &[&fixture.root, &target.root],
        );
    }
    for (path, _) in &deployment_files {
        assert_no_secrets(&fs::read(path).unwrap(), &[&fixture.root, &target.root]);
    }
    assert_no_secrets(
        &fs::read(&target.reference).unwrap(),
        &[&fixture.root, &target.root],
    );
}

#[test]
fn actual_service_handoff_rejects_equal_usage_but_different_records_and_source_can_continue() {
    let fixture = Fixture::new();
    fixture.verify_original_then_update();
    let target = CopyTarget::new(&fixture);
    assert_eq!(DIVERGED_SOURCE.len(), DIVERGED_TARGET.len());
    let host = fixture.host(true);
    let mut source = Store::open(
        &fixture.database(),
        fixture.key(),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    source
        .begin_copy(
            &host,
            &target.database,
            target.key(&fixture.context),
            &|| false,
        )
        .unwrap()
        .commit(&host)
        .unwrap()
        .close()
        .unwrap();
    assert_eq!(
        source
            .begin_write(
                &host,
                RECORD,
                Some(2),
                DIVERGED_SOURCE,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(3)
    );
    source.close().unwrap();
    drop(source);
    let mut destination = Store::open(
        &target.database,
        target.key(&fixture.context),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        destination
            .begin_write(
                &host,
                RECORD,
                Some(2),
                DIVERGED_TARGET,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(3)
    );
    destination.close().unwrap();
    drop(destination);
    // Both histories used the normal CAS API with the same record ID, number
    // of commits and final byte length. Revision and aggregate Usage equality
    // must never stand in for comparing authenticated record contents.
    let deployment = fixture.deployment_identity();
    let target_reference = identity(&target.reference);
    let source_before = identity(&fixture.database()).sha256;
    let target_before = identity(&target.database).sha256;
    let mut bytes = Zeroizing::new(Vec::from(&b"yes\n"[..]));
    fixture.supply(&mut bytes, b"open storage\n", true);
    bytes.extend_from_slice(b"approve storage read\nyes\napprove storage write\nyes\n");
    target.handoff(&mut bytes, true);
    bytes.extend_from_slice(
        b"status\nlock authorization\nstatus\nunlock authorization\nstart app\n",
    );
    fixture.supply(&mut bytes, b"unlock storage\n", true);
    bytes.extend_from_slice(b"status\napprove app\nyes\nstart app\napprove storage read\nyes\napprove storage write\nyes\nstatus\n");
    target.handoff(&mut bytes, true);
    bytes.extend_from_slice(b"quit\n");
    let output = fixture.run_command(
        fixture.command_for(&fixture.reference(), &fixture.reference_hash, Some(&target)),
        &bytes,
        false,
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        control_responses(&output),
        [
            "control_ok",
            "control_ok",
            "control_ok",
            "control_rejected storage_copy_mismatch",
            "control_ok",
            "control_ok",
            "control_rejected permission_denied",
            "control_ok",
            "control_ok",
            "control_ok",
            "control_ok",
            "control_ok",
            "control_rejected storage_copy_mismatch",
        ]
    );
    assert_eq!(
        startup_messages(&output.stdout)
            .iter()
            .filter(|line| *line == "storage_root_required")
            .count(),
        4
    );
    let statuses = service_statuses(&output);
    assert_eq!(statuses.len(), 4);
    assert_eq!(statuses[1]["authorization_locked"], true);
    assert_eq!(statuses[2]["application"]["state"], "disabled");
    assert_eq!(statuses[2]["application"]["call_error"], "plugin_disabled");
    assert_reenabled_status(&statuses[0], &statuses[3]);
    assert_eq!(identity(&fixture.database()).sha256, source_before);
    assert_eq!(identity(&target.database).sha256, target_before);

    let mut host = fixture.host(false);
    let mut source = Store::open(
        &fixture.database(),
        fixture.key(),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        source.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageRead,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    let record = source
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 3);
    assert!(
        record.value.as_slice() == DIVERGED_SOURCE,
        "mismatch changed the source record"
    );
    assert_eq!(
        source
            .begin_write(
                &host,
                RECORD,
                Some(3),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(
        source
            .begin_write(
                &host,
                RECORD,
                Some(3),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(4)
    );
    source.close().unwrap();
    drop(source);
    let mut source = Store::open(
        &fixture.database(),
        fixture.key(),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    let record = source
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 4);
    assert!(
        record.value.as_slice() == COPY_UPDATED,
        "source did not recover a fresh legal write"
    );
    source.close().unwrap();
    drop(source);
    let mut destination = Store::open(
        &target.database,
        target.key(&fixture.context),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    let record = destination
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 3);
    assert!(
        record.value.as_slice() == DIVERGED_TARGET,
        "mismatch changed the destination record"
    );
    destination.close().unwrap();
    drop(destination);
    assert_eq!(identity(&target.database).sha256, target_before);
    assert_eq!(fixture.deployment_identity(), deployment);
    assert_eq!(identity(&target.reference), target_reference);
    for directory in ["database", "copy-database"] {
        assert_encrypted_database(
            &fixture.startup.0.join(directory),
            &fixture.manifest.name,
            &[&fixture.root, &target.root],
        );
    }
    for bytes in [&output.stdout, &output.stderr] {
        assert_no_secrets(bytes, &[&fixture.root, &target.root]);
    }
    for (path, _) in &deployment {
        assert_no_secrets(&fs::read(path).unwrap(), &[&fixture.root, &target.root]);
    }
    assert_no_secrets(
        &fs::read(&target.reference).unwrap(),
        &[&fixture.root, &target.root],
    );
}

#[test]
fn actual_service_creates_only_after_fresh_write_consent_and_never_reinitializes_an_existing_store()
{
    let fixture = Fixture::without_database();
    // The external controller retains the encrypted DEK reference before the
    // service can reserve a database name. The file's own hash is not current
    // authority; that expectation is independently supplied to each process.
    fs::File::open(fixture.reference())
        .unwrap()
        .sync_all()
        .unwrap();
    fs::File::open(fixture.reference().parent().unwrap())
        .unwrap()
        .sync_all()
        .unwrap();
    let deployment = fixture.deployment_identity();
    let mut denied = Zeroizing::new(Vec::from(&b"yes\n"[..]));
    fixture.supply(&mut denied, b"create storage\n", false);
    fixture.supply(&mut denied, b"open storage\n", true);
    fixture.supply(&mut denied, b"create storage\n", true);
    denied.extend_from_slice(b"approve storage read\nyes\n");
    fixture.supply(&mut denied, b"create storage\n", true);
    denied.extend_from_slice(b"lock authorization\n");
    fixture.supply(&mut denied, b"create storage\n", true);
    denied.extend_from_slice(b"quit\n");
    let output = fixture.run(&denied, false);
    assert_eq!(
        output.status.code(),
        Some(0),
        "creation service stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    assert_eq!(
        control_responses(&output),
        [
            "control_rejected storage_key_integrity",
            "control_rejected storage_unavailable",
            "control_rejected permission_denied",
            "control_ok",
            "control_rejected permission_denied",
            "control_ok",
            "control_rejected authorization_locked",
        ]
    );
    assert!(!fixture.database().try_exists().unwrap());
    assert_eq!(
        fs::read_dir(fixture.database().parent().unwrap())
            .unwrap()
            .count(),
        0
    );
    assert_eq!(fixture.deployment_identity(), deployment);

    let mut accepted = Zeroizing::new(Vec::from(&b"yes\nstatus\napprove storage write\nyes\n"[..]));
    fixture.supply(&mut accepted, b"create storage\n", true);
    accepted.extend_from_slice(b"status\n");
    fixture.supply(&mut accepted, b"create storage\n", true);
    fixture.supply(&mut accepted, b"open storage\n", true);
    accepted.extend_from_slice(b"quit\n");
    let output = fixture.run(&accepted, false);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        control_responses(&output),
        [
            "control_ok",
            "control_ok",
            "control_rejected storage_attached",
            "control_rejected storage_attached"
        ]
    );
    let statuses = service_statuses(&output);
    assert_eq!(statuses.len(), 2);
    assert_eq!(statuses[0], statuses[1]);
    assert!(fixture.database().is_file());
    fixture.assert_encrypted();
    assert_eq!(fixture.deployment_identity(), deployment);

    // Creation supplied no grant to this new owner and left an empty store.
    // Each direction must receive its own current decision before real I/O.
    let mut host = fixture.host(false);
    let mut store = Store::open(
        &fixture.database(),
        fixture.key(),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                None,
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                None,
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(1)
    );
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    store.close().unwrap();
    drop(store);
    fixture.verify_original_then_update();
    let database = identity(&fixture.database()).sha256;

    // The new process has no inherited StorageWrite grant. After fresh
    // consent, explicit creation must reject the existing file; opening it is
    // a separate operation and cannot reset the retained record or revision.
    let mut existing = Zeroizing::new(Vec::from(&b"yes\nstatus\n"[..]));
    fixture.supply(&mut existing, b"create storage\n", true);
    existing.extend_from_slice(b"approve storage write\nyes\n");
    fixture.supply(&mut existing, b"create storage\n", true);
    fixture.supply(&mut existing, b"open storage\n", true);
    existing.extend_from_slice(b"status\nquit\n");
    let output = fixture.run(&existing, false);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        control_responses(&output),
        [
            "control_rejected permission_denied",
            "control_ok",
            "control_rejected storage_exists",
            "control_ok"
        ]
    );
    let statuses = service_statuses(&output);
    assert_eq!(statuses.len(), 2);
    assert_eq!(statuses[0], statuses[1]);
    assert_eq!(identity(&fixture.database()).sha256, database);
    assert_eq!(fixture.deployment_identity(), deployment);

    let mut host = fixture.host(false);
    let mut store = Store::open(
        &fixture.database(),
        fixture.key(),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    assert_eq!(
        store.begin_read(&host, RECORD).err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageRead,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 2);
    assert!(record.value.as_slice() == UPDATED);
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(2),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .err(),
        Some("permission_denied")
    );
    host.decide(
        &fixture.manifest.name,
        Capability::StorageWrite,
        Consent::Allow,
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(
        store
            .begin_write(
                &host,
                RECORD,
                Some(2),
                COPY_UPDATED,
                ekdys_storage::Compression::Disabled
            )
            .unwrap()
            .commit(&host),
        Ok(3)
    );
    store.close().unwrap();
    drop(store);
    let mut store = Store::open(
        &fixture.database(),
        fixture.key(),
        fixture.context.clone(),
        &host,
    )
    .unwrap();
    let record = store
        .begin_read(&host, RECORD)
        .unwrap()
        .finish(&host)
        .unwrap()
        .unwrap();
    assert_eq!(record.revision, 3);
    assert!(record.value.as_slice() == COPY_UPDATED);
    store.close().unwrap();
    drop(store);
    fixture.assert_encrypted();
    assert_eq!(fixture.deployment_identity(), deployment);
}

#[test]
fn actual_service_opens_locks_and_resupplies_without_granting_then_fresh_owners_recover() {
    let fixture = Fixture::new();
    let deployment_files = fixture.deployment_identity();
    let database = identity(&fixture.database()).sha256;
    let mut bytes = Zeroizing::new(Vec::from(&b"yes\nstatus\n"[..]));
    fixture.supply(&mut bytes, b"open storage\n", true);
    bytes.extend_from_slice(b"status\n");
    fixture.supply(&mut bytes, b"open storage\n", true);
    bytes.extend_from_slice(
        b"status\napprove storage read\nyes\napprove storage write\nyes\nlock authorization\nstatus\nunlock authorization\nstatus\nstart app\n",
    );
    fixture.supply(&mut bytes, b"unlock storage\n", false);
    bytes.extend_from_slice(b"status\n");
    fixture.supply(&mut bytes, b"unlock storage\n", true);
    bytes.extend_from_slice(
        b"status\nstart app\napprove app\nyes\nstatus\nstart app\napprove storage read\ndeny\napprove storage read\nyes\napprove storage write\nyes\nstatus\nquit\n",
    );
    let output = fixture.run(&bytes, false);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let messages = startup_messages(&output.stdout);
    assert!(
        messages
            .iter()
            .any(|line| line.starts_with("ready localhost:"))
    );
    assert_eq!(
        messages
            .iter()
            .filter(|line| *line == "storage_root_required")
            .count(),
        4
    );
    assert_eq!(
        control_responses(&output),
        [
            "control_ok",
            "control_rejected storage_attached",
            "control_ok",
            "control_ok",
            "control_ok",
            "control_ok",
            "control_rejected permission_denied",
            "control_rejected storage_key_integrity",
            "control_ok",
            "control_rejected permission_denied",
            "control_ok",
            "control_ok",
            "control_rejected application_consent_denied",
            "control_ok",
            "control_ok",
        ]
    );
    let statuses = service_statuses(&output);
    assert_eq!(statuses.len(), 9);
    assert_eq!(statuses[0]["application"]["state"], "enabled");
    assert_eq!(
        statuses[0]["application"]["call_error"],
        serde_json::Value::Null
    );
    assert_eq!(statuses[1], statuses[0]);
    assert_eq!(statuses[2], statuses[0]);
    assert_eq!(statuses[3]["authorization_locked"], true);
    assert_eq!(
        statuses[3]["application"]["call_error"],
        "authorization_locked"
    );
    assert_eq!(statuses[4]["authorization_locked"], false);
    assert_eq!(statuses[4]["application"]["state"], "disabled");
    assert_eq!(statuses[4]["application"]["call_error"], "plugin_disabled");
    for status in &statuses[5..8] {
        assert_eq!(
            status, &statuses[4],
            "key supply must not enable or approve the app"
        );
    }
    assert_reenabled_status(&statuses[0], &statuses[8]);
    assert_eq!(fixture.deployment_identity(), deployment_files);
    assert_eq!(identity(&fixture.database()).sha256, database);
    fixture.assert_encrypted();

    // A second actual service has independent Host decisions and no retained
    // DataKey. It supplies the same immutable reference and anonymous root.
    let mut fresh = Zeroizing::new(Vec::from(&b"yes\nstatus\n"[..]));
    fixture.supply(&mut fresh, b"open storage\n", true);
    fresh.extend_from_slice(b"status\nquit\n");
    let reopened = fixture.run(&fresh, false);
    assert_eq!(reopened.status.code(), Some(0));
    assert!(reopened.stderr.is_empty());
    let statuses = service_statuses(&reopened);
    assert_eq!(statuses.len(), 2);
    assert_eq!(statuses[0], statuses[1]);
    assert_eq!(fixture.deployment_identity(), deployment_files);
    assert_eq!(identity(&fixture.database()).sha256, database);
    fixture.verify_original_then_update();
}

#[test]
fn incomplete_or_non_fifo_root_supply_stops_the_real_service_and_releases_ownership() {
    let fixture = Fixture::new();
    let deployment_files = fixture.deployment_identity();
    let database = identity(&fixture.database());
    for length in [0, 31] {
        let mut bytes = Zeroizing::new(Vec::from(&b"yes\nopen storage\n"[..]));
        bytes.extend_from_slice(&fixture.root[..length]);
        let output = fixture.run(&bytes, false);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stderr, b"invalid_storage_root\n");
        let messages = startup_messages(&output.stdout);
        assert_eq!(
            messages
                .iter()
                .filter(|line| *line == "storage_root_required")
                .count(),
            1
        );
        assert!(!messages.iter().any(|line| line == "control_ok"));
        assert_eq!(fixture.deployment_identity(), deployment_files);
        assert_eq!(identity(&fixture.database()), database);
    }
    let mut bytes = Zeroizing::new(Vec::from(&b"yes\n"[..]));
    fixture.supply(&mut bytes, b"open storage\n", true);
    let output = fixture.run(&bytes, true);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, b"storage_root_requires_pipe\n");
    assert!(
        !startup_messages(&output.stdout)
            .iter()
            .any(|line| line == "storage_root_required")
    );
    assert_eq!(fixture.deployment_identity(), deployment_files);
    assert_eq!(identity(&fixture.database()), database);

    let mut recovered = Zeroizing::new(Vec::from(&b"yes\n"[..]));
    fixture.supply(&mut recovered, b"open storage\n", true);
    recovered.extend_from_slice(b"quit\n");
    let output = fixture.run(&recovered, false);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(fixture.deployment_identity(), deployment_files);
    fixture.verify_original_then_update();
}

#[path = "storage/backup.rs"]
mod backup;

#[path = "storage/history_backup.rs"]
mod history_backup;

#[path = "storage/recovery_retirement.rs"]
mod recovery_retirement;
