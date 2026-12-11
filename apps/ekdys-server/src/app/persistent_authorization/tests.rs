use super::*;
use crate::app::tests::assert_control_action;
use std::{
    fs::{self, DirBuilder},
    os::unix::{fs::DirBuilderExt, net::UnixStream},
    path::PathBuf,
    sync::{Mutex, atomic::AtomicU64},
};

struct StateDirectory(PathBuf);

impl StateDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ekdys-storage-decisions-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("private state directory unavailable: {error}"),
            }
        }
    }

    fn path(&self) -> PathBuf {
        self.0.join("authorization.state")
    }
}

impl Drop for StateDirectory {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !thread::panicking() {
            result.expect("private state cleanup failed");
        }
    }
}

fn admitted(manifest: &Manifest) -> Package {
    let manifest = serde_json::to_string(manifest).unwrap();
    let source = "synthetic permission control";
    Package::from_parts(&manifest, source.into()).unwrap()
}

fn confirmation(hash: &str) -> ControlInput<UnixStream> {
    let (reader, mut writer) = UnixStream::pair().unwrap();
    writer
        .write_all(format!("commit authorization {hash}\n").as_bytes())
        .unwrap();
    ControlInput::new(reader)
}

#[test]
fn storage_decisions_bind_exact_application_keys_and_commit_before_grant_but_revoke_before_commit()
{
    let directory = StateDirectory::new();
    let path = directory.path();
    let key = AuthorizationKey::new(Zeroizing::new([0x53; 32]));
    let binding = [0x68; 32];
    let hash = AuthorizationStateStore::initialize(&path, &key, &binding).unwrap();
    let mut store = AuthorizationStateStore::load(&path, &hash, &key, &binding).unwrap();
    let unlocked = store.prepare(false, &key).unwrap();
    store.commit(&unlocked, &key).unwrap();
    let mut manifest = Manifest::parse(include_str!(
        "../../../../../tests/fixtures/plugins/chat-ts/plugin.json"
    ))
    .unwrap();
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        manifest.permissions.push(Permission {
            capability,
            scope: "self".into(),
            purpose: "Read and update private synthetic records".into(),
            required: false,
        });
    }
    let application = admitted(&manifest);
    let extension = admitted(
        &Manifest::parse(include_str!(
            "../../../../../tests/fixtures/plugins/autoreply-ts/plugin.json"
        ))
        .unwrap(),
    );
    let app_key = PermissionKey::for_package(&application, Capability::AppHandle).unwrap();
    let extension_key = PermissionKey::for_package(&extension, Capability::EventRead).unwrap();
    let read_key = PermissionKey::for_package(&application, Capability::StorageRead).unwrap();
    let write_key = PermissionKey::for_package(&application, Capability::StorageWrite).unwrap();
    let mut persistent =
        PersistentAuthorization::new(store, &key, &application, Some(&extension)).unwrap();
    let (_sender, input) = bounded(1, QueueMetrics::default());
    let (control, commands) = actor::control_channel(8, &input);
    let commands = Mutex::new(commands);

    for (index, (capability, target)) in [
        (Capability::StorageRead, read_key),
        (Capability::StorageWrite, write_key),
    ]
    .into_iter()
    .enumerate()
    {
        let before = fs::read(&path).unwrap();
        let mut prepared = persistent
            .prepare_permission(capability, true, &control)
            .unwrap();
        assert!(
            commands.lock().unwrap().try_recv().is_err(),
            "grant preceded confirmation"
        );
        assert!(fs::read(&path).unwrap() == before);
        if index == 0 {
            assert_eq!(
                persistent.finish_permission(
                    prepared,
                    &mut confirmation(&"0".repeat(64)),
                    &[],
                    &control,
                ),
                Err("authorization_state_unconfirmed")
            );
            assert!(
                commands.lock().unwrap().try_recv().is_err(),
                "unconfirmed grant reached actor"
            );
            assert!(fs::read(&path).unwrap() == before);
            assert_eq!(persistent.store.state().decision(target), None);
            prepared = persistent
                .prepare_permission(capability, true, &control)
                .unwrap();
        }
        let expected = prepared.candidate.hash().to_owned();
        let actor_path = path.clone();
        let expected_file = expected.clone();
        thread::scope(|scope| {
            let actor = scope.spawn(|| {
                let command = commands
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap();
                assert_control_action(
                    command.action,
                    ControlAction::ApproveApplication(capability),
                );
                let persisted = fs::read(&actor_path).unwrap();
                let observed = ring::digest::digest(&ring::digest::SHA256, &persisted)
                    .as_ref()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                assert_eq!(observed, expected_file);
                command.reply.send("control_ok".into()).unwrap();
            });
            assert_eq!(
                persistent
                    .finish_permission(prepared, &mut confirmation(&expected), &[], &control,),
                Ok("control_ok".into())
            );
            actor.join().unwrap();
        });
        assert_eq!(persistent.store.state().decision(target), Some(true));
        assert_eq!(persistent.store.state().decision(app_key), None);
        assert_eq!(persistent.store.state().decision(extension_key), None);

        let before = fs::read(&path).unwrap();
        let prepared = thread::scope(|scope| {
            let actor = scope.spawn(|| {
                let command = commands
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap();
                assert_control_action(command.action, ControlAction::RevokeApplication(capability));
                assert!(fs::read(&path).unwrap() == before);
                command.reply.send("control_ok".into()).unwrap();
            });
            let prepared = persistent
                .prepare_permission(capability, false, &control)
                .unwrap();
            actor.join().unwrap();
            prepared
        });
        assert!(fs::read(&path).unwrap() == before);
        assert_eq!(persistent.store.state().decision(target), Some(true));
        let expected = prepared.candidate.hash().to_owned();
        assert_eq!(
            persistent.finish_permission(prepared, &mut confirmation(&expected), &[], &control,),
            Ok("control_ok".into())
        );
        assert_eq!(persistent.store.state().decision(target), Some(false));
        assert!(
            commands.lock().unwrap().try_recv().is_err(),
            "denial was followed by a grant"
        );
    }
    let expected = persistent.store.expected_hash();
    drop(persistent);
    let reopened = AuthorizationStateStore::load(&path, &expected, &key, &binding).unwrap();
    assert_eq!(reopened.state().revision(), 6);
    for target in [read_key, write_key] {
        assert_eq!(reopened.state().decision(target), Some(false));
    }
    for target in [app_key, extension_key] {
        assert_eq!(reopened.state().decision(target), None);
    }
}
