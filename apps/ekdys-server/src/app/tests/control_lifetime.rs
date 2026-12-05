//! One reply owner cancels any management request when its caller cannot finish.
use super::*;

#[test]
fn configuration_work_does_not_restart_the_management_deadline() {
    for completed in [false, true] {
        let (control, commands) = management_channel(8);
        let owner = thread::spawn(move || {
            let forwarded =
                match commands.recv_timeout(CONTROL_REPLY_TIMEOUT + Duration::from_millis(250)) {
                    Ok(request) => {
                        request.reply.send("control_ok".into()).unwrap();
                        true
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => false,
                    Err(error) => panic!("management queue disconnected: {error}"),
                };
            (commands, forwarded)
        });
        let effects = std::cell::Cell::new(0);
        let manage = |_: ManagementCommand| {
            effects.set(effects.get() + 1);
            // Model an already entered synchronous configuration owner. This
            // work cannot be hard interrupted or inferred to have rolled back.
            thread::sleep(CONTROL_REPLY_TIMEOUT + Duration::from_millis(50));
            Ok(if completed {
                ManagementUpdate::Completed
            } else {
                ManagementUpdate::Authorization(denied_deployment_policy())
            })
        };
        let result = control_response(
            format!("apply authorization {CONFIGURATION_HASH}"),
            &control,
            &manage,
        );
        let (commands, forwarded) = owner.join().unwrap();

        // Recover before asserting the red outcome so all fixture owners are
        // joined even against the previous production implementation.
        let owner = thread::spawn(move || {
            let request = commands.recv_timeout(CONTROL_REPLY_TIMEOUT).unwrap();
            assert_control_action(
                request.action,
                ControlAction::ApplyAuthorization(denied_deployment_policy()),
            );
            request.reply.send("control_ok".into()).unwrap();
            assert!(commands.try_recv().is_err(), "expired update was replayed");
        });
        let recovered = control_response(
            format!("apply authorization {CONFIGURATION_HASH}"),
            &control,
            &|_| Ok(ManagementUpdate::Authorization(denied_deployment_policy())),
        );
        owner.join().unwrap();
        assert_eq!(recovered, Ok("control_ok".into()));
        assert_eq!(effects.get(), 1, "configuration owner was retried");
        assert!(!forwarded, "expired policy reached the actor");
        assert_eq!(result, Err("control_deadline"));
    }
}

#[test]
fn control_reply_timeout_and_disconnect_cancel_only_the_original_request_without_replay() {
    for timeout in [true, false] {
        let (control, commands) = management_channel(8);
        let (accepted, acceptance) = mpsc::sync_channel(1);
        let (release, released) = mpsc::sync_channel(1);
        let owner = thread::spawn(move || {
            let mut command = commands.recv_timeout(CONTROL_REPLY_TIMEOUT).unwrap();
            accepted.send(()).unwrap();
            if timeout {
                released.recv_timeout(CONTROL_REPLY_TIMEOUT * 2).unwrap();
                assert!(command.reply.send("control_ok".into()).is_err());
                assert!(command.is_cancelled());
            } else {
                // A request remains observable after losing its receiver. The
                // reply disconnect must retire the same operation signal.
                let (replacement, _unused) = mpsc::sync_channel(1);
                drop(std::mem::replace(&mut command.reply, replacement));
                released.recv_timeout(CONTROL_REPLY_TIMEOUT).unwrap();
                assert!(command.is_cancelled());
            }
            assert!(
                commands.try_recv().is_err(),
                "management request was replayed"
            );
        });
        let result = actor_response(
            ControlAction::Command("start app".into()),
            &control,
            Instant::now() + CONTROL_REPLY_TIMEOUT,
        );
        acceptance.recv_timeout(CONTROL_REPLY_TIMEOUT).unwrap();
        assert_eq!(
            result,
            Err(if timeout {
                "control_deadline"
            } else {
                "control_unavailable"
            })
        );
        release.send(()).unwrap();
        owner.join().unwrap();

        let (control, commands) = management_channel(8);
        let owner = thread::spawn(move || {
            let request = commands.recv_timeout(CONTROL_REPLY_TIMEOUT).unwrap();
            assert!(!request.is_cancelled());
            request
                .reply
                .send("control_rejected application_already_running".into())
                .unwrap();
        });
        assert_eq!(
            actor_response(
                ControlAction::Command("start app".into()),
                &control,
                Instant::now() + CONTROL_REPLY_TIMEOUT
            ),
            Ok("control_rejected application_already_running".into())
        );
        owner.join().unwrap();
    }
}

#[test]
fn control_wait_preserves_original_deadline_and_cancels_queue_failure_abandonment_or_unwind() {
    let action = || ControlAction::Command("status".into());
    let (control, commands) = management_channel(1);
    assert_eq!(
        actor_response(action(), &control, Instant::now()),
        Err("control_deadline")
    );
    assert!(commands.try_recv().is_err(), "expired action was enqueued");
    let (request, wait) = Control::new(action(), Instant::now());
    assert!(wait.deadline() <= Instant::now());
    assert_eq!(wait.wait(), Err("control_deadline"));
    assert!(request.is_cancelled());
    for full in [true, false] {
        let (control, commands) = management_channel(1);
        if full {
            let (request, _waiting) =
                Control::new(action(), Instant::now() + CONTROL_REPLY_TIMEOUT);
            control.try_send(request).unwrap();
            assert_eq!(
                actor_response(action(), &control, Instant::now() + CONTROL_REPLY_TIMEOUT),
                Err("control_unavailable")
            );
            assert!(
                matches!(commands.try_recv().unwrap().action, ControlAction::Command(command) if command == "status")
            );
            assert!(commands.try_recv().is_err());
        } else {
            drop(commands);
            assert_eq!(
                actor_response(action(), &control, Instant::now() + CONTROL_REPLY_TIMEOUT),
                Err("control_unavailable")
            );
        }
    }
    let (request, reply) = Control::new(action(), Instant::now() + CONTROL_REPLY_TIMEOUT);
    drop(reply);
    assert!(request.is_cancelled());
    let (request, reply) = Control::new(action(), Instant::now() + CONTROL_REPLY_TIMEOUT);
    let unwind = std::panic::catch_unwind(move || {
        let _wait = reply;
        panic!("synthetic management owner unwinding");
    });
    assert!(unwind.is_err());
    assert!(request.is_cancelled());
}
