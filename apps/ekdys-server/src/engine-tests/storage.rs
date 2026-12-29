//! Real SQLCipher records attached to the application's original Engine Host.
//! Synthetic records do not change the event protocol or qualify root custody.

use super::*;
use crate::actor::{Control, ControlAction};
use crate::authorization::policy::AuthorizationPolicy;
use ekdys_storage::{Context, DataKey, Limits, SealedKey};
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
    sync::atomic::AtomicU64,
};
use zeroize::Zeroizing;

const APPLICATION: &str = "dev.test.application";
const NAMESPACE: &str = "subject:storage";
const RECORD: &str = "draft:document";
const ORIGINAL: &[u8] = b"EKDYS_ENGINE_STORAGE_SYNTHETIC_ORIGINAL";
const UPDATED: &[u8] = b"EKDYS_ENGINE_STORAGE_SYNTHETIC_UPDATED";
const EPOCH: u64 = 1;
static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

#[path = "storage/cancellation.rs"]
mod cancellation;
#[path = "../../../../plugins/chat-ts/test/rust/storage.rs"]
mod chat;
#[path = "storage/data.rs"]
mod data;
#[path = "storage/data_actor.rs"]
mod data_actor;
#[path = "storage/plugin_api.rs"]
mod plugin_api;
#[path = "storage/publication.rs"]
mod publication;
#[path = "storage/request_lifecycle.rs"]
mod request_lifecycle;
#[path = "storage/upload.rs"]
mod upload;

struct StorageActor {
    _input: crate::queue::Sender<crate::Command>,
    input_metrics: crate::queue::QueueMetrics,
    control: crate::actor::ControlSender,
    shutdown: Arc<AtomicBool>,
    owner: Option<thread::JoinHandle<Result<(), &'static str>>>,
}

impl StorageActor {
    fn new(engine: Engine) -> Self {
        let actor_metrics = crate::queue::QueueMetrics::default();
        let (bus, input) = crate::queue::bounded(32, actor_metrics.clone());
        let (control, commands) = crate::actor::control_channel(8, &input);
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = shutdown.clone();
        let input_metrics = actor_metrics.clone();
        let owner = thread::spawn(move || {
            crate::actor::run(
                crate::actor::Application {
                    selection_workers: std::num::NonZeroU32::new(2).unwrap(),
                    ..engine.into()
                },
                input,
                commands,
                stop,
                actor_metrics,
                crate::queue::QueueMetrics::default(),
                crate::net::Metrics::default(),
            )
        });
        Self {
            _input: bus,
            input_metrics,
            control,
            shutdown,
            owner: Some(owner),
        }
    }

    fn action(&self, action: ControlAction) -> String {
        let (request, response) = Control::new(action, Instant::now() + Duration::from_secs(3));
        assert!(self.control.try_send(request).is_ok());
        response.wait().unwrap()
    }

    fn command(&self, command: &str) -> String {
        self.action(ControlAction::Command(command.into()))
    }

    fn finish(mut self) {
        self.shutdown.store(true, Ordering::Release);
        assert_eq!(self.owner.take().unwrap().join().unwrap(), Ok(()));
    }
}

impl Drop for StorageActor {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(owner) = self.owner.take() {
            let result = owner.join();
            if !thread::panicking() {
                assert_eq!(result.unwrap(), Ok(()));
            }
        }
    }
}

struct Fixture {
    directory: PathBuf,
    root: Zeroizing<[u8; 32]>,
    sealed: SealedKey,
    expected_hash: [u8; 32],
    context: Context,
}

impl Fixture {
    fn new() -> Self {
        Self::for_application(APPLICATION)
    }

    fn for_application(application: &str) -> Self {
        let mut root = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(root.as_mut()).unwrap();
        let context = Context::new(
            [0x52; 16],
            application,
            NAMESPACE,
            Limits::new(4, 262_144).unwrap(),
        )
        .unwrap();
        let sealed = SealedKey::generate(Zeroizing::new(*root), &context, EPOCH).unwrap();
        let expected_hash = sealed.hash();
        let directory = std::env::temp_dir().join(format!(
            "ekdys-engine-storage-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed),
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        Self {
            directory,
            root,
            sealed,
            expected_hash,
            context,
        }
    }

    fn database(&self) -> PathBuf {
        self.directory.join("records.db")
    }

    fn key(&self) -> DataKey {
        SealedKey::open(
            self.sealed.as_bytes(),
            &self.expected_hash,
            Zeroizing::new(*self.root),
            &self.context,
            EPOCH,
        )
        .unwrap()
    }

    fn unrelated_key(&self) -> DataKey {
        let sealed = SealedKey::generate(Zeroizing::new(*self.root), &self.context, EPOCH).unwrap();
        SealedKey::open(
            sealed.as_bytes(),
            &sealed.hash(),
            Zeroizing::new(*self.root),
            &self.context,
            EPOCH,
        )
        .unwrap()
    }

    fn assert_encrypted(&self) {
        let mut files = 0;
        for entry in fs::read_dir(&self.directory).unwrap() {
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
            for value in [
                ORIGINAL,
                UPDATED,
                self.root.as_slice(),
                APPLICATION.as_bytes(),
                NAMESPACE.as_bytes(),
            ] {
                assert!(
                    !bytes.windows(value.len()).any(|window| window == value),
                    "engine_storage_plaintext_visible"
                );
            }
            files += 1;
        }
        assert!(files > 0);
    }

    fn database_hash(&self) -> Vec<u8> {
        digest(&SHA256, &fs::read(self.database()).unwrap())
            .as_ref()
            .to_vec()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory)
            .expect("remove only the owned synthetic database directory");
    }
}

fn storage_application() -> Package {
    let app = application();
    let mut manifest = serde_json::to_value(app.manifest()).unwrap();
    let permissions = manifest["permissions"].as_array_mut().unwrap();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        permissions.push(json!({
            "capability":capability,
            "scope":"self",
            "purpose":"Read and save synthetic private documents",
            "required":false,
        }));
    }
    admitted_package(&manifest.to_string(), app.source())
}

fn construct_storage_engine(startup: StartupAuthorization, with_extension: bool) -> Engine {
    let app = storage_application();
    let extension = with_extension.then(extension);
    let policy = crate::test_support::authorization_policy(&app, extension.as_ref());
    Engine::new(
        app,
        extension,
        Duration::from_secs(900),
        evaluator(),
        crate::test_support::subject_ids(),
        policy,
        startup,
    )
    .unwrap()
}

fn storage_engine(startup: StartupAuthorization, with_extension: bool) -> Engine {
    let mut engine = construct_storage_engine(startup, with_extension);
    if startup == StartupAuthorization::Approved {
        for capability in [Capability::StorageRead, Capability::StorageWrite] {
            engine.approve_application(capability).unwrap();
        }
    }
    engine
}

fn start_application(engine: &mut Engine) {
    engine.approve_application(Capability::AppHandle).unwrap();
    engine.control("start app").unwrap();
}

fn record(engine: &mut Engine, revision: u64, expected: &[u8]) {
    let record = engine.read_storage(RECORD).unwrap().unwrap();
    assert_eq!(record.revision, revision);
    assert!(
        record.value.as_slice() == expected,
        "engine_storage_record_mismatch"
    );
}

#[test]
fn storage_creation_and_new_engine_reopen_require_separate_current_decisions() {
    let fixture = Fixture::new();
    let path = fixture.database();
    let app = storage_application();
    let mut required_storage = serde_json::to_value(app.manifest()).unwrap();
    required_storage["permissions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|permission| permission["capability"] == "host.storage.read")
        .unwrap()["required"] = json!(true);
    let mut missing_handler = serde_json::to_value(app.manifest()).unwrap();
    missing_handler["permissions"]
        .as_array_mut()
        .unwrap()
        .retain(|permission| permission["capability"] != "host.app.handle");
    for manifest in [required_storage, missing_handler] {
        let app = admitted_package(&manifest.to_string(), app.source());
        let policy = crate::test_support::authorization_policy(&app, None);
        assert_eq!(
            Engine::new(
                app,
                None,
                Duration::from_secs(900),
                evaluator(),
                crate::test_support::subject_ids(),
                policy,
                StartupAuthorization::Approved,
            )
            .err()
            .unwrap()
            .code(),
            "invalid_application_package"
        );
    }
    let mut startup_approved = construct_storage_engine(StartupAuthorization::Approved, false);
    assert!(startup_approved.view().is_ok());
    assert_eq!(
        startup_approved.create_storage(&path, fixture.key(), fixture.context.clone()),
        Err("permission_denied")
    );
    assert!(!path.exists());
    send(
        &mut startup_approved,
        1,
        "application startup does not approve private storage",
    )
    .unwrap();
    drop(startup_approved);
    let mut undeclared = super::engine(false);
    assert_eq!(
        undeclared.open_storage(&path, fixture.key(), fixture.context.clone()),
        Err("permission_undeclared")
    );
    assert_eq!(
        undeclared.create_storage(&path, fixture.key(), fixture.context.clone()),
        Err("permission_undeclared")
    );
    assert!(!path.exists());
    let mut engine = storage_engine(StartupAuthorization::AwaitingConsent, false);
    assert_eq!(
        engine.read_storage(RECORD).err(),
        Some("storage_unavailable")
    );
    assert_eq!(
        engine.unlock_storage(fixture.key()),
        Err("storage_unavailable")
    );
    assert_eq!(
        engine.create_storage(&path, fixture.key(), fixture.context.clone()),
        Err("plugin_disabled")
    );
    assert!(!path.exists());

    start_application(&mut engine);
    assert_eq!(
        engine.create_storage(&path, fixture.key(), fixture.context.clone()),
        Err("permission_denied")
    );
    assert!(!path.exists());
    engine
        .approve_application(Capability::StorageWrite)
        .unwrap();
    let other = Context::new(
        *fixture.context.store_id(),
        "dev.test.other",
        NAMESPACE,
        fixture.context.limits(),
    )
    .unwrap();
    assert_eq!(
        engine.create_storage(&path, fixture.key(), other),
        Err("storage_wrong_application")
    );
    let other = Context::new([0x53; 16], APPLICATION, NAMESPACE, fixture.context.limits()).unwrap();
    assert_eq!(
        engine.create_storage(&path, fixture.key(), other),
        Err("storage_key_context_failed")
    );
    assert!(!path.exists());
    engine
        .create_storage(&path, fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        engine.open_storage(&path, fixture.key(), fixture.context.clone()),
        Err("storage_attached")
    );
    assert_eq!(
        engine.write_storage(RECORD, None, ORIGINAL, ekdys_storage::Compression::Disabled),
        Ok(1)
    );
    assert_eq!(engine.read_storage(RECORD).err(), Some("permission_denied"));
    engine.approve_application(Capability::StorageRead).unwrap();
    record(&mut engine, 1, ORIGINAL);
    engine.close_storage().unwrap();
    assert_eq!(
        engine.read_storage(RECORD).err(),
        Some("storage_unavailable")
    );
    fixture.assert_encrypted();
    drop(engine);

    let mut reopened = storage_engine(StartupAuthorization::AwaitingConsent, false);
    reopened
        .open_storage(&path, fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(reopened.read_storage(RECORD).err(), Some("plugin_disabled"));
    start_application(&mut reopened);
    assert_eq!(
        reopened.read_storage(RECORD).err(),
        Some("permission_denied")
    );
    reopened
        .approve_application(Capability::StorageRead)
        .unwrap();
    record(&mut reopened, 1, ORIGINAL);
    assert_eq!(
        reopened.write_storage(
            RECORD,
            Some(1),
            UPDATED,
            ekdys_storage::Compression::Disabled
        ),
        Err("permission_denied")
    );
    reopened
        .approve_application(Capability::StorageWrite)
        .unwrap();
    assert_eq!(
        reopened.write_storage(
            RECORD,
            Some(1),
            UPDATED,
            ekdys_storage::Compression::Disabled
        ),
        Ok(2)
    );
    record(&mut reopened, 2, UPDATED);
    reopened.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn typed_creation_with_a_lost_reply_preserves_the_store_and_requires_fresh_owner_decisions() {
    let fixture = Fixture::new();
    let path = fixture.database();
    let actor = StorageActor::new(construct_storage_engine(
        StartupAuthorization::AwaitingConsent,
        false,
    ));
    let create = || ControlAction::CreateStorage {
        path: path.clone(),
        context: fixture.context.clone(),
        key: fixture.key(),
    };
    assert_eq!(actor.action(create()), "control_rejected plugin_disabled");
    assert!(!path.exists());
    assert_eq!(
        actor.action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    assert_eq!(actor.command("start app"), "control_ok");
    assert_eq!(actor.action(create()), "control_rejected permission_denied");
    assert!(!path.exists());
    assert_eq!(
        actor.action(ControlAction::ApproveApplication(Capability::StorageRead)),
        "control_ok"
    );
    assert_eq!(actor.action(create()), "control_rejected permission_denied");
    assert!(!path.exists());
    assert_eq!(
        actor.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );
    assert_eq!(actor.command("lock authorization"), "control_ok");
    assert_eq!(
        actor.action(create()),
        "control_rejected authorization_locked"
    );
    assert!(!path.exists());
    assert_eq!(actor.command("unlock authorization"), "control_ok");
    assert_eq!(
        actor.action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    assert_eq!(actor.command("start app"), "control_ok");
    assert_eq!(
        actor.action(ControlAction::ApproveApplication(Capability::StorageWrite)),
        "control_ok"
    );

    // Cancelled before admission cannot create or attach storage.
    let (request, response) = Control::new(create(), Instant::now() + Duration::from_secs(3));
    drop(response);
    assert!(actor.control.try_send(request).is_ok());
    actor.command("status");
    assert!(!path.exists());
    // Losing a reply after an actor queue barrier cannot undo a committed create.
    let (request, response) = Control::new(create(), Instant::now() + Duration::from_secs(3));
    assert!(actor.control.try_send(request).is_ok());
    actor.command("status");
    drop(response);
    let status = parse_json(&actor.command("status")).unwrap();
    assert_eq!(status["application"]["state"], "enabled");
    assert!(path.is_file());
    assert_eq!(actor.action(create()), "control_rejected storage_attached");
    actor.finish();
    fixture.assert_encrypted();

    let mut reopened = construct_storage_engine(StartupAuthorization::AwaitingConsent, false);
    reopened
        .open_storage(&path, fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(reopened.read_storage(RECORD).err(), Some("plugin_disabled"));
    start_application(&mut reopened);
    assert_eq!(
        reopened.read_storage(RECORD).err(),
        Some("permission_denied")
    );
    assert_eq!(
        reopened.write_storage(RECORD, None, ORIGINAL, ekdys_storage::Compression::Disabled),
        Err("permission_denied")
    );
    reopened
        .approve_application(Capability::StorageRead)
        .unwrap();
    assert!(reopened.read_storage(RECORD).unwrap().is_none());
    reopened
        .approve_application(Capability::StorageWrite)
        .unwrap();
    assert_eq!(
        reopened.write_storage(RECORD, None, ORIGINAL, ekdys_storage::Compression::Disabled),
        Ok(1)
    );
    record(&mut reopened, 1, ORIGINAL);
    reopened.close_storage().unwrap();
    let hash = fixture.database_hash();
    assert_eq!(
        reopened.create_storage(&path, fixture.key(), fixture.context.clone()),
        Err("storage_exists")
    );
    assert_eq!(fixture.database_hash(), hash);
    reopened
        .open_storage(&path, fixture.key(), fixture.context.clone())
        .unwrap();
    record(&mut reopened, 1, ORIGINAL);
    assert_eq!(
        reopened.write_storage(
            RECORD,
            Some(1),
            UPDATED,
            ekdys_storage::Compression::Disabled
        ),
        Ok(2)
    );
    record(&mut reopened, 2, UPDATED);
    reopened.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn overall_authorization_lock_closes_storage_and_requires_fresh_supply_and_grants() {
    let fixture = Fixture::new();
    let path = fixture.database();
    let mut engine = storage_engine(StartupAuthorization::Approved, false);
    engine
        .create_storage(&path, fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        engine.write_storage(RECORD, None, ORIGINAL, ekdys_storage::Compression::Disabled),
        Ok(1)
    );
    send(
        &mut engine,
        1,
        "normal application work before storage lock",
    )
    .unwrap();
    record(&mut engine, 1, ORIGINAL);

    engine.control("lock authorization").unwrap();
    assert!(engine.host.authorization_locked());
    assert!(engine.state.is_null());
    assert!(engine.view.is_none());
    assert_eq!(engine.read_storage(RECORD).err(), Some("storage_locked"));
    assert_eq!(
        engine.write_storage(
            RECORD,
            Some(1),
            UPDATED,
            ekdys_storage::Compression::Disabled
        ),
        Err("storage_locked")
    );
    assert_eq!(
        engine.unlock_storage(fixture.key()),
        Err("authorization_locked")
    );
    let mut competitor = storage_engine(StartupAuthorization::AwaitingConsent, false);
    assert_eq!(
        competitor.open_storage(&path, fixture.key(), fixture.context.clone()),
        Err("storage_busy")
    );
    let hash = fixture.database_hash();
    let mut wrong_root = Zeroizing::new(*fixture.root);
    wrong_root[0] ^= 1;
    assert_eq!(
        SealedKey::open(
            fixture.sealed.as_bytes(),
            &fixture.expected_hash,
            wrong_root,
            &fixture.context,
            EPOCH
        )
        .err(),
        Some("storage_key_integrity")
    );
    let mut wrong_hash = fixture.expected_hash;
    wrong_hash[0] ^= 1;
    assert_eq!(
        SealedKey::open(
            fixture.sealed.as_bytes(),
            &wrong_hash,
            Zeroizing::new(*fixture.root),
            &fixture.context,
            EPOCH
        )
        .err(),
        Some("storage_key_mismatch")
    );
    assert_eq!(fixture.database_hash(), hash);

    engine.control("unlock authorization").unwrap();
    assert_eq!(engine.read_storage(RECORD).err(), Some("storage_locked"));
    let other = Context::new([0x53; 16], APPLICATION, NAMESPACE, fixture.context.limits()).unwrap();
    let other_material = SealedKey::generate(Zeroizing::new(*fixture.root), &other, EPOCH).unwrap();
    let other_key = SealedKey::open(
        other_material.as_bytes(),
        &other_material.hash(),
        Zeroizing::new(*fixture.root),
        &other,
        EPOCH,
    )
    .unwrap();
    assert_eq!(
        engine.unlock_storage(other_key),
        Err("storage_key_context_failed")
    );
    assert_eq!(fixture.database_hash(), hash);
    assert_eq!(
        engine.unlock_storage(fixture.unrelated_key()),
        Err("storage_integrity_failed")
    );
    assert_eq!(engine.read_storage(RECORD).err(), Some("storage_locked"));
    engine.unlock_storage(fixture.key()).unwrap();
    assert_eq!(engine.read_storage(RECORD).err(), Some("plugin_disabled"));
    start_application(&mut engine);
    assert_eq!(engine.read_storage(RECORD).err(), Some("permission_denied"));
    engine.approve_application(Capability::StorageRead).unwrap();
    record(&mut engine, 1, ORIGINAL);
    assert_eq!(
        engine.write_storage(
            RECORD,
            Some(1),
            UPDATED,
            ekdys_storage::Compression::Disabled
        ),
        Err("permission_denied")
    );
    engine
        .approve_application(Capability::StorageWrite)
        .unwrap();
    assert_eq!(
        engine.write_storage(
            RECORD,
            Some(1),
            UPDATED,
            ekdys_storage::Compression::Disabled
        ),
        Ok(2)
    );
    record(&mut engine, 2, UPDATED);
    engine.close_storage().unwrap();

    competitor
        .open_storage(&path, fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        competitor.read_storage(RECORD).err(),
        Some("plugin_disabled")
    );
    start_application(&mut competitor);
    competitor
        .approve_application(Capability::StorageRead)
        .unwrap();
    record(&mut competitor, 2, UPDATED);
    competitor.close_storage().unwrap();
    // Typed controls move the non-exportable key into the production actor.
    // Opening and cold resupply preserve the original Host's decisions.
    let actor = StorageActor::new(competitor);
    assert_eq!(
        actor.action(ControlAction::OpenStorage {
            path: path.clone(),
            context: fixture.context.clone(),
            key: fixture.key(),
        }),
        "control_ok"
    );
    assert_eq!(
        actor.action(ControlAction::OpenStorage {
            path: path.clone(),
            context: fixture.context.clone(),
            key: fixture.key(),
        }),
        "control_rejected storage_attached"
    );
    assert_eq!(actor.command("lock authorization"), "control_ok");
    assert_eq!(
        actor.action(ControlAction::UnlockStorage(fixture.key())),
        "control_rejected authorization_locked"
    );
    assert_eq!(actor.command("unlock authorization"), "control_ok");
    assert_eq!(
        actor.action(ControlAction::UnlockStorage(fixture.unrelated_key())),
        "control_rejected storage_integrity_failed"
    );
    assert_eq!(
        actor.action(ControlAction::UnlockStorage(fixture.key())),
        "control_ok"
    );
    let status = parse_json(&actor.command("status")).unwrap();
    assert_eq!(status["authorization_locked"], false);
    assert_eq!(status["application"]["state"], "disabled");
    assert_eq!(
        actor.command("start app"),
        "control_rejected permission_denied"
    );
    assert_eq!(
        actor.action(ControlAction::ApproveApplication(Capability::AppHandle)),
        "control_ok"
    );
    assert_eq!(actor.command("start app"), "control_ok");
    actor.finish();
    let mut after_shutdown = storage_engine(StartupAuthorization::AwaitingConsent, false);
    after_shutdown
        .open_storage(&path, fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        after_shutdown.read_storage(RECORD).err(),
        Some("plugin_disabled")
    );
    start_application(&mut after_shutdown);
    after_shutdown
        .approve_application(Capability::StorageRead)
        .unwrap();
    record(&mut after_shutdown, 2, UPDATED);
    after_shutdown.close_storage().unwrap();
    fixture.assert_encrypted();
}

#[test]
fn storage_decisions_and_policy_restriction_preserve_current_event_business() {
    let fixture = Fixture::new();
    let mut engine = storage_engine(StartupAuthorization::Approved, true);
    send(
        &mut engine,
        1,
        "normal application and extension before private records",
    )
    .unwrap();
    assert!(drain(&mut engine).into_iter().all(|result| result.is_ok()));
    let business = |engine: &Engine| {
        (
            engine.state.clone(),
            engine.view.clone(),
            engine.revision(),
            engine.input_revision(),
            engine.highest_request.clone(),
            serde_json::to_value(engine.metrics()).unwrap(),
        )
    };
    let before = business(&engine);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        engine.write_storage(RECORD, None, ORIGINAL, ekdys_storage::Compression::Disabled),
        Ok(1)
    );
    record(&mut engine, 1, ORIGINAL);
    assert_eq!(business(&engine), before);

    assert_eq!(
        engine.revoke_application(Capability::StorageRead),
        Ok(ControlEffect::Unchanged)
    );
    assert_eq!(engine.read_storage(RECORD).err(), Some("permission_denied"));
    assert_eq!(
        engine.write_storage(
            RECORD,
            Some(1),
            UPDATED,
            ekdys_storage::Compression::Disabled
        ),
        Ok(2)
    );
    assert_eq!(
        engine.revoke_application(Capability::StorageWrite),
        Ok(ControlEffect::Unchanged)
    );
    assert_eq!(
        engine.write_storage(
            RECORD,
            Some(2),
            ORIGINAL,
            ekdys_storage::Compression::Disabled
        ),
        Err("permission_denied")
    );
    assert_eq!(business(&engine), before);
    engine.approve_application(Capability::StorageRead).unwrap();
    record(&mut engine, 2, UPDATED);
    engine
        .approve_application(Capability::StorageWrite)
        .unwrap();
    send(
        &mut engine,
        2,
        "fresh application and extension work after storage-only decisions",
    )
    .unwrap();
    let results = drain(&mut engine);
    assert_eq!(results.len(), 1);
    assert!(results.into_iter().all(|result| result.is_ok()));

    let entries = std::iter::once(engine.app.as_ref()).chain(engine.extension.as_deref()).map(|package| {
        let capabilities = package.manifest().permissions.iter().map(|permission| permission.capability)
            .filter(|capability| package.manifest().name != APPLICATION || *capability != Capability::StorageWrite)
            .collect::<Vec<_>>();
        json!({"id":package.manifest().name,"packageHash":crate::encoding::encode_hex(package.sha256()),"capabilities":capabilities})
    }).collect::<Vec<_>>();
    let policy = AuthorizationPolicy::from_value(json!(entries)).unwrap();
    let before = business(&engine);
    assert_eq!(
        engine.apply_authorization(policy),
        Ok(ControlEffect::Unchanged)
    );
    assert_eq!(business(&engine), before);
    record(&mut engine, 2, UPDATED);
    assert_eq!(
        engine.write_storage(
            RECORD,
            Some(2),
            ORIGINAL,
            ekdys_storage::Compression::Disabled
        ),
        Err("policy_denied")
    );
    assert_eq!(
        engine.approve_application(Capability::StorageWrite),
        Err("policy_denied")
    );
    assert_eq!(business(&engine), before);
    send(
        &mut engine,
        3,
        "signed storage-only restriction preserves current application",
    )
    .unwrap();
    assert!(drain(&mut engine).into_iter().all(|result| result.is_ok()));
    engine.close_storage().unwrap();
    fixture.assert_encrypted();
}
