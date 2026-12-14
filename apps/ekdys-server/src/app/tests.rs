use super::*;
use ekdys_server::bootstrap::credentials::sign_bootstrap;
use std::{os::unix::net::UnixStream, path::PathBuf, time::Instant};

const CONFIGURATION_HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

mod control_lifetime;

fn management_channel(capacity: usize) -> (ControlSender, mpsc::Receiver<Control>) {
    let (_sender, input) = bounded(1, QueueMetrics::default());
    actor::control_channel(capacity, &input)
}

pub(super) fn assert_control_action(actual: ControlAction, expected: ControlAction) {
    match (actual, expected) {
        (ControlAction::Command(actual), ControlAction::Command(expected)) => {
            assert_eq!(actual, expected);
        }
        (
            ControlAction::ApproveApplication(actual),
            ControlAction::ApproveApplication(expected),
        )
        | (ControlAction::RevokeApplication(actual), ControlAction::RevokeApplication(expected))
        | (ControlAction::ApproveExtension(actual), ControlAction::ApproveExtension(expected)) => {
            assert_eq!(actual, expected)
        }
        (
            ControlAction::ApplyAuthorization(actual),
            ControlAction::ApplyAuthorization(expected),
        ) => assert_eq!(actual, expected),
        _ => panic!("unexpected control action"),
    }
}

fn denied_deployment_policy() -> AuthorizationPolicy {
    use ekdys_server::bootstrap::credentials::BootstrapConfiguration;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let administrator = Ed25519KeyPair::from_seed_unchecked(&[49; 32]).unwrap();
    let administrator = administrator
        .public_key()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let payload = serde_json::json!({
        "administrator":{"id":"administrator:owner","publicKey":administrator},
        "subjects":[{"id":"subject:1","credentialHash":"a".repeat(64)},
                    {"id":"subject:2","credentialHash":"b".repeat(64)}],
        "authorizationState":null,"authorization":[],
    })
    .to_string();
    let proof = sign_bootstrap(&[41; 32], &payload).unwrap();
    let hash = ring::digest::digest(&ring::digest::SHA256, payload.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let trust = BootstrapTrust::from_hex(&proof.public_key, &hash).unwrap();
    BootstrapConfiguration::from_json(
        &serde_json::json!({"payload":payload,"signature":proof.signature}).to_string(),
        &trust,
    )
    .unwrap()
    .into_parts()
    .2
}

fn app_manifest() -> Manifest {
    Manifest::parse(include_str!(
        "../../../../tests/fixtures/plugins/chat-ts/plugin.json"
    ))
    .unwrap()
}

fn storage_manifest() -> Manifest {
    let mut manifest = app_manifest();
    for capability in [
        Capability::StorageRead,
        Capability::StorageWrite,
        Capability::RecordRead,
        Capability::RecordWrite,
    ] {
        manifest.permissions.push(Permission {
            capability,
            scope: "self".into(),
            purpose: "Read and update private synthetic records".into(),
            required: false,
        });
    }
    manifest
}

fn extension_manifest() -> Manifest {
    Manifest::parse(include_str!(
        "../../../../tests/fixtures/plugins/autoreply-ts/plugin.json"
    ))
    .unwrap()
}

struct MarkReleased(Arc<AtomicBool>);

impl Drop for MarkReleased {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Clone, Copy)]
enum Failure {
    ActorPanic,
    NetworkError,
    NetworkPanic,
    UnexpectedExit,
}

fn wait_for_shutdown(shutdown: &AtomicBool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !shutdown.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "supervisor did not stop its owner"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn startup_application_consent_consumes_only_app_handle_confirmation_then_control_continues() {
    let (reader, mut writer) = UnixStream::pair().unwrap();
    writer.write_all(b"yes\nmetrics\n").unwrap();
    let mut input = ControlInput::new(reader);
    let manifest = storage_manifest();
    assert_eq!(
        request_startup_consent(&manifest, &mut input, &[], |capability| {
            capability == Capability::AppHandle
        }),
        Ok(Some(true))
    );
    match input.read_line(&[]).unwrap() {
        ControlRead::Line(command) => assert_eq!(command, "metrics"),
        _ => panic!("startup consumed a later management command"),
    }
}

#[test]
fn credential_management_bypasses_a_full_actor_mailbox_then_control_recovers() {
    let (control, commands) = management_channel(1);
    let (request, _waiting) = Control::new(
        ControlAction::Command("metrics".into()),
        Instant::now() + CONTROL_REPLY_TIMEOUT,
    );
    control.try_send(request).unwrap();
    let called = std::cell::RefCell::new(Vec::new());
    let manage = |command| {
        let error = match &command {
            ManagementCommand::RevokeSession(id) | ManagementCommand::RevokeCredential(id)
                if id == "subject:2" =>
            {
                Some("session_lock_failed")
            }
            ManagementCommand::ApplyCredentials(hash) if hash.is_empty() => {
                Some("invalid_configuration_hash")
            }
            _ => None,
        };
        called.borrow_mut().push(command);
        error.map_or(Ok(ManagementUpdate::Completed), Err)
    };
    for (command, expected) in [
        ("revoke session subject:1", "control_ok"),
        (
            "revoke session subject:2",
            "control_rejected session_lock_failed",
        ),
        ("revoke credential subject:1", "control_ok"),
        (
            "revoke credential subject:2",
            "control_rejected session_lock_failed",
        ),
        (
            &format!("apply credentials {CONFIGURATION_HASH}"),
            "control_ok",
        ),
        (
            "apply credentials ",
            "control_rejected invalid_configuration_hash",
        ),
    ] {
        assert_eq!(
            control_response(command.into(), &control, &manage),
            Ok(expected.into())
        );
    }
    let expected_calls = [
        ManagementCommand::RevokeSession("subject:1".into()),
        ManagementCommand::RevokeSession("subject:2".into()),
        ManagementCommand::RevokeCredential("subject:1".into()),
        ManagementCommand::RevokeCredential("subject:2".into()),
        ManagementCommand::ApplyCredentials(CONFIGURATION_HASH.into()),
        ManagementCommand::ApplyCredentials(String::new()),
    ];
    assert_eq!(*called.borrow(), expected_calls);
    // Credential management neither uses nor discards the queued actor command.
    assert_control_action(
        commands.try_recv().unwrap().action,
        ControlAction::Command("metrics".into()),
    );
    assert!(commands.try_recv().is_err());

    let invalid = [
        "revoke session",
        "revoke session 1",
        "revoke session 2",
        "revoke session subject:",
        "revoke session subject:1 extra",
        "revoke session 0",
        "revoke session 3",
        "revoke session 01",
        "revoke session +1",
        "revoke session 1 extra",
        "revoke  session 1",
        "revoke credential",
        "revoke credential 1",
        "revoke credential 2",
        "revoke credential subject:UPPER",
        "revoke credential subject:2 extra",
        "revoke credential 0",
        "revoke credential 3",
        "revoke credential 01",
        "revoke credential +1",
        "revoke credential 1 extra",
        "revoke  credential 1",
        "apply credentials",
        "apply credential",
        "apply  credentials hash",
        "approve app",
        "approve app extra",
        "approve extension read",
        "approve extension subscribe",
        "approve extension invoke",
        "approve extension",
        "approve extension app",
        "approve extension read extra",
    ];
    let actor = thread::spawn(move || {
        for expected in invalid.into_iter().chain(["metrics"]) {
            let command = commands.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_control_action(command.action, ControlAction::Command(expected.into()));
            command
                .reply
                .send(if expected == "metrics" {
                    "metrics_ok".into()
                } else {
                    "control_rejected unknown_control".into()
                })
                .unwrap();
        }
    });
    for command in invalid {
        assert_eq!(
            control_response(command.into(), &control, &manage),
            Ok("control_rejected unknown_control".into())
        );
    }
    assert_eq!(
        control_response("metrics".into(), &control, &manage),
        Ok("metrics_ok".into())
    );
    actor.join().unwrap();
    assert_eq!(*called.borrow(), expected_calls);
}

#[test]
fn verified_authorization_updates_require_actor_capacity_and_preserve_its_rejection() {
    let (control, commands) = management_channel(1);
    let (request, _waiting) = Control::new(
        ControlAction::Command("metrics".into()),
        Instant::now() + CONTROL_REPLY_TIMEOUT,
    );
    control.try_send(request).unwrap();
    let manage = |command| match command {
        ManagementCommand::ApplyAuthorization(hash) if hash == CONFIGURATION_HASH => {
            Ok(ManagementUpdate::Authorization(denied_deployment_policy()))
        }
        ManagementCommand::ApplyAuthorization(_) => Err("invalid_configuration_hash"),
        _ => panic!("authorization route changed another owner"),
    };
    assert_eq!(
        control_response("apply authorization ".into(), &control, &manage),
        Ok("control_rejected invalid_configuration_hash".into())
    );
    assert_eq!(
        control_response(
            format!("apply authorization {CONFIGURATION_HASH}"),
            &control,
            &manage
        ),
        Err("control_unavailable")
    );
    assert_control_action(
        commands.try_recv().unwrap().action,
        ControlAction::Command("metrics".into()),
    );
    assert!(commands.try_recv().is_err());
    let actor = thread::spawn(move || {
        let command = commands.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_control_action(
            command.action,
            ControlAction::ApplyAuthorization(denied_deployment_policy()),
        );
        command
            .reply
            .send("control_rejected authorization_update_not_restrictive".into())
            .unwrap();
        assert!(commands.try_recv().is_err());
    });
    assert_eq!(
        control_response(
            format!("apply authorization {CONFIGURATION_HASH}"),
            &control,
            &manage
        ),
        Ok("control_rejected authorization_update_not_restrictive".into())
    );
    actor.join().unwrap();
}

#[test]
fn an_accepted_actor_action_with_a_lost_reply_is_unknown_and_never_replayed() {
    let (control, commands) = management_channel(8);
    let (observed, receipt) = mpsc::sync_channel(1);
    let (finished, completion) = mpsc::sync_channel(1);
    let actor = thread::spawn(move || {
        let command = commands.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_control_action(
            command.action,
            ControlAction::Command("unlock authorization".into()),
        );
        // The owner has accepted the action; its effect can no longer be
        // inferred from failure to receive the final response.
        observed.send(()).unwrap();
        drop(command.reply);
        completion.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(commands.try_recv().is_err(), "unknown action was replayed");
    });
    let result = actor_response(
        ControlAction::Command("unlock authorization".into()),
        &control,
        Instant::now() + CONTROL_REPLY_TIMEOUT,
    );
    let observed = receipt.recv_timeout(Duration::from_secs(2));
    finished.send(()).unwrap();
    actor.join().unwrap();
    observed.unwrap();
    assert_eq!(result, Err("control_unavailable"));
}

#[test]
fn normal_commands_then_background_failure_stop_open_or_partial_input_and_join_every_owner() {
    for failure in [
        Failure::ActorPanic,
        Failure::NetworkError,
        Failure::NetworkPanic,
        Failure::UnexpectedExit,
    ] {
        for tail in [
            "",
            "met",
            "approve app\n",
            "approve app\ny",
            "approve extension read\n",
            "approve extension invoke\ny",
        ] {
            let (reader, mut writer) = UnixStream::pair().unwrap();
            let (actor_exit, actor_lifetime) = UnixStream::pair().unwrap();
            let (network_exit, network_lifetime) = UnixStream::pair().unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let actor_released = Arc::new(AtomicBool::new(false));
            let network_released = Arc::new(AtomicBool::new(false));
            let (control, commands) = management_channel(8);
            let (steps, completed) = mpsc::channel();
            let session_steps = steps.clone();
            let (fail_actor, actor_failure) = mpsc::channel();
            let (fail_network, network_failure) = mpsc::channel();
            let actor_shutdown = shutdown.clone();
            let actor_mark = actor_released.clone();
            let actor = thread::spawn(move || {
                let _lifetime = actor_lifetime;
                let _released = MarkReleased(actor_mark);
                for expected in ["metrics", "stop extension"] {
                    let command = commands.recv_timeout(Duration::from_secs(2)).unwrap();
                    assert_control_action(command.action, ControlAction::Command(expected.into()));
                    command.reply.send("control_ok".into()).unwrap();
                    steps.send(()).unwrap();
                }
                if matches!(failure, Failure::ActorPanic | Failure::UnexpectedExit) {
                    actor_failure.recv_timeout(Duration::from_secs(2)).unwrap();
                    if matches!(failure, Failure::ActorPanic) {
                        panic!("synthetic actor failure");
                    }
                } else {
                    wait_for_shutdown(&actor_shutdown);
                }
                assert!(commands.try_recv().is_err(), "partial command was executed");
                Ok(())
            });
            let network_shutdown = shutdown.clone();
            let network_mark = network_released.clone();
            let network = thread::spawn(move || {
                let _lifetime = network_lifetime;
                let _released = MarkReleased(network_mark);
                match failure {
                    Failure::NetworkError | Failure::NetworkPanic => {
                        network_failure
                            .recv_timeout(Duration::from_secs(2))
                            .unwrap();
                        if matches!(failure, Failure::NetworkPanic) {
                            panic!("synthetic network failure");
                        }
                        Err("network_owner_failed")
                    }
                    _ => {
                        wait_for_shutdown(&network_shutdown);
                        Ok(())
                    }
                }
            });
            let threads = BackgroundThreads {
                actor,
                network,
                actor_exit,
                network_exit,
                account: None,
                shutdown: shutdown.clone(),
            };
            let (results, result) = mpsc::channel();
            let supervisor = thread::spawn(move || {
                let session_commands = std::cell::RefCell::new(
                    [
                        ManagementCommand::RevokeSession("subject:1".into()),
                        ManagementCommand::RevokeCredential("subject:2".into()),
                        ManagementCommand::ApplyCredentials(CONFIGURATION_HASH.into()),
                    ]
                    .into_iter(),
                );
                results
                    .send(threads.supervise(
                        &mut ControlInput::new(reader),
                        (&app_manifest(), Some(&extension_manifest())),
                        control,
                        "localhost:0",
                        ManagementState::default(),
                        |command| {
                            assert_eq!(session_commands.borrow_mut().next(), Some(command));
                            session_steps.send(()).unwrap();
                            Ok(ManagementUpdate::Completed)
                        },
                    ))
                    .unwrap();
                assert!(session_commands.borrow_mut().next().is_none());
            });
            writer
                .write_all(
                    format!(
                        "metrics\nrevoke session subject:1\nrevoke credential subject:2\napply credentials {CONFIGURATION_HASH}\nstop extension\n{tail}"
                    )
                    .as_bytes(),
                )
                .unwrap();
            for _ in 0..5 {
                completed.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            let _ = fail_actor.send(());
            let _ = fail_network.send(());
            let received = result.recv_timeout(Duration::from_secs(2));
            // Keep the write end open until after the bounded-return check.
            // Closing it first would hide a supervisor still blocked on stdin.
            drop(writer);
            supervisor.join().unwrap();
            let expected = match failure {
                Failure::ActorPanic => "actor_failed",
                Failure::NetworkError => "network_owner_failed",
                Failure::NetworkPanic => "network_failed",
                Failure::UnexpectedExit => "background_owner_exited",
            };
            assert_eq!(received.unwrap(), Err(expected));
            assert!(shutdown.load(Ordering::Acquire));
            assert!(actor_released.load(Ordering::Acquire));
            assert!(network_released.load(Ordering::Acquire));
        }
    }
}

#[derive(Clone, Copy)]
enum ControlEnd {
    Eof,
    Quit,
    FullUnterminatedLine,
    Confirmation(&'static str, ConfirmationEnd),
    MissingExtension,
    MissingStorage,
}

#[derive(Clone, Copy)]
enum ConfirmationEnd {
    Eof,
    FullLine,
    Truncated,
    Invalid,
}

fn shutdown_after_metrics(
    ending: ControlEnd,
    actor_result: Result<(), &'static str>,
    network_result: Result<(), &'static str>,
) -> Result<(), &'static str> {
    let (reader, writer) = UnixStream::pair().unwrap();
    let mut writer = Some(writer);
    let (actor_exit, actor_lifetime) = UnixStream::pair().unwrap();
    let (network_exit, network_lifetime) = UnixStream::pair().unwrap();
    let shutdown = Arc::new(AtomicBool::new(false));
    let actor_released = Arc::new(AtomicBool::new(false));
    let network_released = Arc::new(AtomicBool::new(false));
    let (control, commands) = management_channel(8);
    let (metrics, completed) = mpsc::channel();
    let actor_shutdown = shutdown.clone();
    let actor_mark = actor_released.clone();
    let actor = thread::spawn(move || {
        let _lifetime = actor_lifetime;
        let _released = MarkReleased(actor_mark);
        let count = if matches!(
            ending,
            ControlEnd::MissingExtension | ControlEnd::MissingStorage
        ) {
            2
        } else {
            1
        };
        for _ in 0..count {
            let command = commands.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_control_action(command.action, ControlAction::Command("metrics".into()));
            command.reply.send("metrics_ok".into()).unwrap();
            metrics.send(()).unwrap();
        }
        wait_for_shutdown(&actor_shutdown);
        assert!(
            commands.try_recv().is_err(),
            "terminal input was sent to the actor"
        );
        actor_result
    });
    let network_shutdown = shutdown.clone();
    let network_mark = network_released.clone();
    let network = thread::spawn(move || {
        let _lifetime = network_lifetime;
        let _released = MarkReleased(network_mark);
        wait_for_shutdown(&network_shutdown);
        network_result
    });
    let threads = BackgroundThreads {
        actor,
        network,
        actor_exit,
        network_exit,
        account: None,
        shutdown: shutdown.clone(),
    };
    let (results, result) = mpsc::channel();
    let supervisor = thread::spawn(move || {
        let extension = extension_manifest();
        let application = if matches!(
            ending,
            ControlEnd::Confirmation("approve storage read" | "approve storage write", _)
        ) {
            storage_manifest()
        } else {
            app_manifest()
        };
        results
            .send(threads.supervise(
                &mut ControlInput::new(reader),
                (
                    &application,
                    if matches!(ending, ControlEnd::MissingExtension) {
                        None
                    } else {
                        Some(&extension)
                    },
                ),
                control,
                "localhost:0",
                ManagementState::default(),
                |_| panic!("ordinary shutdown must not revoke a session"),
            ))
            .unwrap();
    });
    let submitted = (|| {
        writer
            .as_mut()
            .unwrap()
            .write_all(b"metrics\n")
            .map_err(|_| "metrics input failed")?;
        completed
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "metrics did not complete")?;
        match ending {
            ControlEnd::Eof => drop(writer.take()),
            ControlEnd::Quit => writer
                .as_mut()
                .unwrap()
                .write_all(b"quit\n")
                .map_err(|_| "quit input failed")?,
            ControlEnd::FullUnterminatedLine => writer
                .as_mut()
                .unwrap()
                .write_all(&[b'x'; 256])
                .map_err(|_| "full line input failed")?,
            ControlEnd::Confirmation(command, confirmation) => {
                writer
                    .as_mut()
                    .unwrap()
                    .write_all(format!("{command}\n").as_bytes())
                    .map_err(|_| "approval input failed")?;
                match confirmation {
                    ConfirmationEnd::Eof => drop(writer.take()),
                    ConfirmationEnd::FullLine => writer
                        .as_mut()
                        .unwrap()
                        .write_all(&[b'x'; 256])
                        .map_err(|_| "full confirmation failed")?,
                    ConfirmationEnd::Truncated => {
                        writer
                            .as_mut()
                            .unwrap()
                            .write_all(b"yes")
                            .map_err(|_| "partial confirmation failed")?;
                        drop(writer.take());
                    }
                    ConfirmationEnd::Invalid => writer
                        .as_mut()
                        .unwrap()
                        .write_all(&[0xff, b'\n'])
                        .map_err(|_| "invalid confirmation failed")?,
                }
            }
            ControlEnd::MissingExtension => writer.as_mut().unwrap()
                .write_all(b"approve extension read\napprove extension subscribe\napprove extension invoke\nmetrics\nquit\n")
                .map_err(|_| "missing extension management input failed")?,
            ControlEnd::MissingStorage => writer.as_mut().unwrap()
                .write_all(b"approve storage read\napprove storage write\nrevoke storage read\nrevoke storage write\nmetrics\nquit\n")
                .map_err(|_| "undeclared storage management input failed")?,
        }
        Ok::<(), &'static str>(())
    })();
    let received = if submitted.is_ok() {
        result.recv_timeout(Duration::from_secs(2))
    } else {
        Err(mpsc::RecvTimeoutError::Disconnected)
    };
    // Quit and the impossible full line must finish while stdin remains open.
    // On failure, release the input and stop the stubs before any assertion.
    drop(writer);
    if received.is_err() {
        shutdown.store(true, Ordering::Release);
    }
    supervisor.join().unwrap();
    submitted.unwrap();
    assert!(shutdown.load(Ordering::Acquire));
    assert!(actor_released.load(Ordering::Acquire));
    assert!(network_released.load(Ordering::Acquire));
    received.unwrap()
}

#[test]
fn user_quit_or_eof_stops_and_joins_both_owners_without_reporting_background_failure() {
    for ending in [ControlEnd::Eof, ControlEnd::Quit] {
        assert_eq!(shutdown_after_metrics(ending, Ok(()), Ok(())), Ok(()));
    }
}

#[test]
fn user_shutdown_preserves_cleanup_errors_and_network_priority_before_a_new_run_recovers() {
    for ending in [ControlEnd::Eof, ControlEnd::Quit] {
        for (network_result, expected) in [
            (Ok(()), Err("extension_panicked")),
            (Err("network_owner_failed"), Err("network_owner_failed")),
        ] {
            assert_eq!(
                shutdown_after_metrics(ending, Err("extension_panicked"), network_result),
                expected
            );
            assert_eq!(shutdown_after_metrics(ending, Ok(()), Ok(())), Ok(()));
        }
    }
}

#[test]
fn metrics_then_full_unterminated_line_stops_open_input_and_a_new_run_recovers() {
    assert_eq!(
        shutdown_after_metrics(ControlEnd::FullUnterminatedLine, Ok(()), Ok(())),
        Err("control_too_large")
    );
    assert_eq!(
        shutdown_after_metrics(ControlEnd::Quit, Ok(()), Ok(())),
        Ok(())
    );
}

#[test]
fn runtime_confirmation_failures_never_approve_and_join_before_a_new_run_recovers() {
    for command in [
        "approve app",
        "approve storage read",
        "approve storage write",
        "approve extension read",
        "approve extension subscribe",
        "approve extension invoke",
    ] {
        for (ending, expected) in [
            (ConfirmationEnd::Eof, Ok(())),
            (ConfirmationEnd::FullLine, Err("control_too_large")),
            (ConfirmationEnd::Truncated, Err("control_truncated")),
            (ConfirmationEnd::Invalid, Err("invalid_control")),
        ] {
            assert_eq!(
                shutdown_after_metrics(ControlEnd::Confirmation(command, ending), Ok(()), Ok(())),
                expected
            );
            assert_eq!(
                shutdown_after_metrics(ControlEnd::Quit, Ok(()), Ok(())),
                Ok(())
            );
        }
    }
}

#[test]
fn missing_extension_approval_does_not_consume_commands_or_install_then_normal_control_recovers() {
    assert_eq!(
        shutdown_after_metrics(ControlEnd::MissingExtension, Ok(()), Ok(())),
        Ok(())
    );
    assert_eq!(
        shutdown_after_metrics(ControlEnd::Quit, Ok(()), Ok(())),
        Ok(())
    );
}

#[test]
fn undeclared_storage_management_never_prompts_or_routes_to_extension_then_control_recovers() {
    assert_eq!(
        shutdown_after_metrics(ControlEnd::MissingStorage, Ok(()), Ok(())),
        Ok(())
    );
    assert_eq!(
        shutdown_after_metrics(ControlEnd::Quit, Ok(()), Ok(())),
        Ok(())
    );
}

#[test]
fn runtime_approval_requires_a_new_yes_for_each_target_and_keeps_other_commands_separate() {
    let (reader, mut writer) = UnixStream::pair().unwrap();
    let (actor_exit, actor_lifetime) = UnixStream::pair().unwrap();
    let (network_exit, network_lifetime) = UnixStream::pair().unwrap();
    let shutdown = Arc::new(AtomicBool::new(false));
    let actor_released = Arc::new(AtomicBool::new(false));
    let network_released = Arc::new(AtomicBool::new(false));
    let (control, commands) = management_channel(8);
    let (steps, completed) = mpsc::channel();
    let actor_shutdown = shutdown.clone();
    let actor_mark = actor_released.clone();
    let actor = thread::spawn(move || {
        let _lifetime = actor_lifetime;
        let _released = MarkReleased(actor_mark);
        for expected in [
            ControlAction::Command("metrics".into()),
            ControlAction::Command("metrics".into()),
            ControlAction::ApproveApplication(Capability::AppHandle),
            ControlAction::ApproveApplication(Capability::StorageRead),
            ControlAction::ApproveApplication(Capability::StorageWrite),
            ControlAction::RevokeApplication(Capability::StorageRead),
            ControlAction::RevokeApplication(Capability::StorageWrite),
            ControlAction::ApproveApplication(Capability::RecordWrite),
            ControlAction::ApproveApplication(Capability::RecordRead),
            ControlAction::RevokeApplication(Capability::RecordWrite),
            ControlAction::RevokeApplication(Capability::RecordRead),
            ControlAction::ApproveExtension(Capability::EventRead),
            ControlAction::Command("metrics".into()),
            ControlAction::ApproveExtension(Capability::EventSubscribe),
            ControlAction::ApproveExtension(Capability::AppInvoke),
            ControlAction::Command("metrics".into()),
        ] {
            let control = commands.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_control_action(control.action, expected);
            control.reply.send("control_ok".into()).unwrap();
            steps.send(()).unwrap();
        }
        wait_for_shutdown(&actor_shutdown);
        assert!(commands.try_recv().is_err());
        Ok(())
    });
    let network_shutdown = shutdown.clone();
    let network_mark = network_released.clone();
    let network = thread::spawn(move || {
        let _lifetime = network_lifetime;
        let _released = MarkReleased(network_mark);
        wait_for_shutdown(&network_shutdown);
        Ok(())
    });
    let threads = BackgroundThreads {
        actor,
        network,
        actor_exit,
        network_exit,
        account: None,
        shutdown: shutdown.clone(),
    };
    let (results, result) = mpsc::channel();
    let supervisor = thread::spawn(move || {
        results
            .send(threads.supervise(
                &mut ControlInput::new(reader),
                (&storage_manifest(), Some(&extension_manifest())),
                control,
                "localhost:0",
                ManagementState::default(),
                |_| panic!("permission approval must not change a session"),
            ))
            .unwrap();
    });
    let submitted = (|| {
        writer
            .write_all(b"metrics\napprove app\ndeny\napprove app\nYES\napprove app\n\nmetrics\n")?;
        for _ in 0..2 {
            completed
                .recv_timeout(Duration::from_secs(2))
                .map_err(io::Error::other)?;
        }
        writer.write_all(b"approve app\n")?;
        // A command alone cannot emit the trusted approval action.
        if completed.recv_timeout(Duration::from_millis(50)) != Err(mpsc::RecvTimeoutError::Timeout)
        {
            return Err(io::Error::other("approved before a new confirmation"));
        }
        writer.write_all(b"yes\napprove storage read\ndeny\napprove storage write\nYES\napprove storage read\nyes\n")?;
        for _ in 0..2 {
            completed
                .recv_timeout(Duration::from_secs(2))
                .map_err(io::Error::other)?;
        }
        writer.write_all(b"approve storage write\n")?;
        if completed.recv_timeout(Duration::from_millis(50)) != Err(mpsc::RecvTimeoutError::Timeout)
        {
            return Err(io::Error::other(
                "storage write approved without its own confirmation",
            ));
        }
        writer.write_all(b"yes\nrevoke storage read\nrevoke storage write\napprove record read\ndeny\napprove record write\nyes\napprove record read\nyes\nrevoke record write\nrevoke record read\napprove extension read\ndeny\napprove extension subscribe\nYES\napprove extension invoke\n\napprove extension read\nyes\nmetrics\n")?;
        for _ in 0..9 {
            completed
                .recv_timeout(Duration::from_secs(2))
                .map_err(io::Error::other)?;
        }
        writer.write_all(b"approve extension subscribe\n")?;
        if completed.recv_timeout(Duration::from_millis(50)) != Err(mpsc::RecvTimeoutError::Timeout)
        {
            return Err(io::Error::other(
                "extension approved without its own confirmation",
            ));
        }
        writer.write_all(b"yes\napprove extension invoke\nyes\nmetrics\nquit\n")?;
        for _ in 0..3 {
            completed
                .recv_timeout(Duration::from_secs(2))
                .map_err(io::Error::other)?;
        }
        Ok::<(), io::Error>(())
    })();
    let received = result.recv_timeout(Duration::from_secs(2));
    drop(writer);
    if received.is_err() {
        shutdown.store(true, Ordering::Release);
    }
    supervisor.join().unwrap();
    submitted.unwrap();
    assert_eq!(received.unwrap(), Ok(()));
    assert!(actor_released.load(Ordering::Acquire));
    assert!(network_released.load(Ordering::Acquire));
}

#[test]
fn private_bootstrap_credentials_reject_file_failures_without_changing_loaded_snapshot_then_reload()
{
    use ekdys_server::bootstrap::credentials::{
        BootstrapTrust, MAX_BOOTSTRAP_BYTES, sign_bootstrap,
    };
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::{
        fs::{self, DirBuilder, OpenOptions},
        os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink},
        sync::atomic::AtomicU64,
    };

    struct CredentialsDirectory(PathBuf);

    impl CredentialsDirectory {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let path = std::env::temp_dir().join(format!(
                    "ekdys-startup-credentials-test-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match DirBuilder::new().mode(0o700).create(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("credentials test directory creation failed: {error}"),
                }
            }
        }

        fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)
                .unwrap();
            file.write_all(bytes).unwrap();
            path
        }
    }

    impl Drop for CredentialsDirectory {
        fn drop(&mut self) {
            let cleanup = fs::remove_dir_all(&self.0);
            if !thread::panicking() {
                cleanup.expect("credentials test directory cleanup failed");
            }
        }
    }

    let directory = CredentialsDirectory::new();
    let administrator_pair = Ed25519KeyPair::from_seed_unchecked(&[49; 32]).unwrap();
    let administrator_key = administrator_pair
        .public_key()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let payload = format!(
        r#"{{"administrator":{{"id":"administrator:owner","publicKey":"{administrator_key}"}},"subjects":[{{"id":"subject:1","credentialHash":"{}"}},{{"id":"subject:2","credentialHash":"{}"}}],"authorizationState":null,"authorization":[]}}"#,
        "a".repeat(64),
        "b".repeat(64)
    );
    let proof = sign_bootstrap(&[41; 32], &payload).unwrap();
    let payload_hash = ring::digest::digest(&ring::digest::SHA256, payload.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let trust = BootstrapTrust::from_hex(&proof.public_key, &payload_hash).unwrap();
    let credentials =
        serde_json::json!({"payload":payload,"signature":proof.signature}).to_string();
    let path = directory.write("credentials.json", credentials.as_bytes());
    let checkpoint_directory = directory.0.join("checkpoint");
    DirBuilder::new()
        .mode(0o700)
        .create(&checkpoint_directory)
        .unwrap();
    let checkpoint = checkpoint_directory.join("current.json");
    initialize_checkpoint(&path, &checkpoint, &trust).unwrap();
    let original = load_configuration(&path, &checkpoint, &trust).unwrap();
    let original_ids = original.into_parts().0.subject_ids();
    let checkpoint_before = fs::read(&checkpoint).unwrap();

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        load_configuration(&path, &checkpoint, &trust).err(),
        Some("secret_file_permissions")
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(load_configuration(&path, &checkpoint, &trust).is_ok());

    let at_limit = format!(
        "{credentials}{}",
        " ".repeat(MAX_BOOTSTRAP_BYTES - credentials.len())
    );
    directory.write("credentials.json", at_limit.as_bytes());
    assert!(load_configuration(&path, &checkpoint, &trust).is_ok());
    directory.write("credentials.json", format!("{at_limit} ").as_bytes());
    assert_eq!(
        load_configuration(&path, &checkpoint, &trust).err(),
        Some("invalid_file")
    );
    directory.write("credentials.json", &[b'[', 0xff, b']']);
    assert_eq!(
        load_configuration(&path, &checkpoint, &trust).err(),
        Some("invalid_file")
    );

    fs::remove_file(&path).unwrap();
    assert_eq!(
        load_configuration(&path, &checkpoint, &trust).err(),
        Some("file_unavailable")
    );
    fs::create_dir(&path).unwrap();
    assert_eq!(
        load_configuration(&path, &checkpoint, &trust).err(),
        Some("invalid_file")
    );
    fs::remove_dir(&path).unwrap();
    let target = directory.write("reviewed-credentials.json", credentials.as_bytes());
    symlink(&target, &path).unwrap();
    assert_eq!(
        load_configuration(&path, &checkpoint, &trust).err(),
        Some("invalid_file")
    );
    assert_eq!(fs::read(&checkpoint).unwrap(), checkpoint_before);

    fs::remove_file(&path).unwrap();
    let restored_payload = format!(
        r#"{{"administrator":{{"id":"administrator:owner","publicKey":"{administrator_key}"}},"subjects":[{{"id":"subject:1","credentialHash":"{}"}},{{"id":"subject:2","credentialHash":"{}"}}],"authorizationState":null,"authorization":[]}}"#,
        "c".repeat(64),
        "d".repeat(64)
    );
    let proof = sign_bootstrap(&[41; 32], &restored_payload).unwrap();
    let restored_hash = ring::digest::digest(&ring::digest::SHA256, restored_payload.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let restored_trust = BootstrapTrust::from_hex(&proof.public_key, &restored_hash).unwrap();
    let restored =
        serde_json::json!({"payload":restored_payload,"signature":proof.signature}).to_string();
    directory.write("credentials.json", restored.as_bytes());
    assert_eq!(
        load_configuration(&path, &checkpoint, &trust).err(),
        Some("bootstrap_configuration_mismatch")
    );
    assert_eq!(
        load_configuration(&path, &checkpoint, &restored_trust).err(),
        Some("credential_checkpoint_mismatch")
    );
    // A fresh bootstrap is an explicit trusted operation, never a loader fallback.
    let restored_directory = directory.0.join("replacement-checkpoint");
    DirBuilder::new()
        .mode(0o700)
        .create(&restored_directory)
        .unwrap();
    let restored_checkpoint = restored_directory.join("current.json");
    initialize_checkpoint(&path, &restored_checkpoint, &restored_trust).unwrap();
    let reloaded = load_configuration(&path, &restored_checkpoint, &restored_trust).unwrap();
    assert_eq!(reloaded.into_parts().0.subject_ids(), original_ids);
    assert_eq!(fs::read(&checkpoint).unwrap(), checkpoint_before);
    let directory_path = directory.0.clone();
    drop(directory);
    assert_eq!(
        fs::symlink_metadata(directory_path).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}
