//! Actual actor queues and encrypted owners, with an application call held at
//! a test-owned barrier so request expiry never relies on database timing.

use super::*;
use crate::actor::{CONTROL_REPLY_TIMEOUT, ControlReply};
use std::cell::Cell;

struct ReleaseOnDrop(SyncSender<()>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

fn maintenance(target: &Fixture, handoff: bool) -> ControlAction {
    if handoff {
        ControlAction::HandoffStorage {
            path: target.database(),
            key: target.key(),
        }
    } else {
        ControlAction::CopyStorage {
            path: target.database(),
            key: target.key(),
        }
    }
}

fn enqueue(actor: &StorageActor, action: ControlAction) -> ControlReply {
    let (request, response) = Control::new(action, Instant::now() + CONTROL_REPLY_TIMEOUT);
    assert!(actor.control.try_send(request).is_ok());
    response
}

fn recovered_records(fixture: &Fixture) {
    let mut recovered = construct_storage_engine(StartupAuthorization::AwaitingConsent, false);
    recovered
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        recovered.read_storage(RECORD).err(),
        Some("plugin_disabled")
    );
    start_application(&mut recovered);
    assert_eq!(
        recovered.read_storage(RECORD).err(),
        Some("permission_denied")
    );
    for capability in [Capability::StorageRead, Capability::StorageWrite] {
        recovered.approve_application(capability).unwrap();
    }
    record(&mut recovered, 1, ORIGINAL);
    assert_eq!(
        recovered.write_storage(
            RECORD,
            Some(1),
            UPDATED,
            ekdys_storage::Compression::Disabled
        ),
        Ok(2)
    );
    record(&mut recovered, 2, UPDATED);
    assert_eq!(
        recovered.write_storage(
            RECORD,
            Some(1),
            ORIGINAL,
            ekdys_storage::Compression::Disabled
        ),
        Err("storage_revision_conflict")
    );
    recovered.close_storage().unwrap();
}

#[test]
fn queued_storage_expiry_or_cancellation_preserves_records_and_a_fresh_request_can_copy_or_handoff()
{
    for handoff in [false, true] {
        for expiry in [false, true] {
            let source = Fixture::new();
            let target = Fixture::new();
            let mut engine = storage_engine(StartupAuthorization::Approved, false);
            engine
                .create_storage(&source.database(), source.key(), source.context.clone())
                .unwrap();
            assert_eq!(
                engine.write_storage(RECORD, None, ORIGINAL, ekdys_storage::Compression::Disabled),
                Ok(1)
            );
            if handoff {
                engine
                    .copy_storage(&target.database(), target.key(), &|| false)
                    .unwrap();
            }
            let source_hash = source.database_hash();
            let target_hash = handoff.then(|| target.database_hash());
            engine.control("stop app").unwrap();

            // A synchronous application restart occupies the real actor. The
            // maintenance request waits behind it with its original deadline.
            let (entered, entrance) = mpsc::sync_channel(1);
            let (release, released) = mpsc::sync_channel(1);
            let released = Mutex::new(released);
            engine.evaluate = Arc::new(move |_, input, _, _| {
                entered.send(()).unwrap();
                released
                    .lock()
                    .unwrap()
                    .recv_timeout(CONTROL_REPLY_TIMEOUT * 2)
                    .map_err(|_| "fixture_restart_deadline")?;
                Ok(application_output(input))
            });
            let actor = StorageActor::new(engine);
            let release = ReleaseOnDrop(release);
            let restarted = enqueue(&actor, ControlAction::Command("start app".into()));
            entrance.recv_timeout(CONTROL_REPLY_TIMEOUT).unwrap();
            let deadline = Instant::now()
                + if expiry {
                    Duration::from_millis(20)
                } else {
                    CONTROL_REPLY_TIMEOUT
                };
            let (request, reply) = Control::new(maintenance(&target, handoff), deadline);
            assert!(actor.control.try_send(request).is_ok());
            if expiry {
                thread::sleep(deadline.saturating_duration_since(Instant::now()));
                assert!(Instant::now() >= deadline);
            } else {
                reply.cancel();
            }
            release.0.send(()).unwrap();
            assert_eq!(restarted.wait().unwrap(), "control_ok");
            assert_eq!(
                reply.wait(),
                Err(if expiry {
                    "control_deadline"
                } else {
                    "control_cancelled"
                })
            );
            assert_eq!(source.database_hash(), source_hash);
            if let Some(hash) = target_hash {
                assert_eq!(target.database_hash(), hash);
            } else {
                assert!(!target.database().exists());
                assert_eq!(fs::read_dir(&target.directory).unwrap().count(), 0);
            }

            // The actor stays usable. Cancellation belongs to the previous
            // request; a fresh explicit maintenance command gets a new signal.
            assert_eq!(actor.action(maintenance(&target, handoff)), "control_ok");
            assert!(actor.command("status").contains("enabled"));
            actor.finish();
            recovered_records(&source);
            recovered_records(&target);
            source.assert_encrypted();
            target.assert_encrypted();
        }
    }
}

#[test]
fn engine_storage_cancellation_is_observed_repeatedly_and_keeps_the_source_available_for_cas() {
    for handoff in [false, true] {
        let source = Fixture::new();
        let target = Fixture::new();
        let mut engine = storage_engine(StartupAuthorization::Approved, false);
        engine
            .create_storage(&source.database(), source.key(), source.context.clone())
            .unwrap();
        let records = [RECORD, "draft:second", "draft:third", "draft:fourth"];
        for (index, identifier) in records.into_iter().enumerate() {
            assert_eq!(
                engine.write_storage(
                    identifier,
                    None,
                    ORIGINAL,
                    ekdys_storage::Compression::Disabled
                ),
                Ok(index as u64 + 1)
            );
        }
        if handoff {
            engine
                .copy_storage(&target.database(), target.key(), &|| false)
                .unwrap();
        }
        let source_hash = source.database_hash();
        let observations = Cell::new(0usize);
        let cancelled = || {
            observations.set(observations.get() + 1);
            // Let this real operation pass several cooperative checkpoints.
            // Native statement/first-insert evidence lives in storage tests;
            // this test verifies Engine forwards the live borrowed observer.
            observations.get() >= 8
        };
        let result = if handoff {
            engine.handoff_storage(&target.database(), target.key(), &cancelled)
        } else {
            engine.copy_storage(&target.database(), target.key(), &cancelled)
        };
        assert_eq!(result, Err("storage_cancelled"));
        assert!(observations.get() > 1);
        assert_eq!(source.database_hash(), source_hash);
        for (index, identifier) in records.into_iter().enumerate() {
            let record = engine.read_storage(identifier).unwrap().unwrap();
            assert_eq!(record.revision, index as u64 + 1);
            assert_eq!(record.value.as_slice(), ORIGINAL);
        }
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
            engine.write_storage(
                RECORD,
                Some(1),
                ORIGINAL,
                ekdys_storage::Compression::Disabled
            ),
            Err("storage_revision_conflict")
        );
        record(&mut engine, 2, UPDATED);
        engine.close_storage().unwrap();
        source.assert_encrypted();
        target.assert_encrypted();
    }
}
