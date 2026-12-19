use super::*;
use std::os::unix::net::UnixStream;

#[test]
fn unexpected_exit_retires_one_generation_and_keeps_management_available() {
    let record = std::env::temp_dir().join(format!("ekdys-service-exit-{}", std::process::id()));
    let deadline = Instant::now() + ekdys_peer::EXCHANGE_TIMEOUT;
    let (socket, _peer) = UnixStream::pair().unwrap();
    let mut channel = Channel::new(socket.as_fd()).unwrap();
    let reading = Cell::new(false);
    let mut supervisor = Supervisor {
        participant_id: "admin".into(),
        deployment: [1; 32],
        plan: Plan {
            serve: None,
            publication: None,
        },
        generation: 1,
        plan_changed: false,
        process: None,
        service_failure: None,
        pending: Some(Pending {
            id: "scheduled".into(),
            action: MaintenanceAction::Restart,
            notice: Change::List,
            generation: 1,
            plan: [0; 32],
            recipients: vec![],
            due: 0,
            confirmed: 0,
            next: Instant::now(),
        }),
        last_maintenance: None,
        expires: deadline,
        journal: Some(
            logs::Journal::open(
                &record,
                logs::log_key(&[2; 32]),
                &[1; 32],
                "admin",
                DEFAULT_LOG_PAGES,
            )
            .unwrap(),
        ),
        log_poll_ms: None,
        announcements: None,
        registration: None,
        native_update: None,
        managed_directory: false,
        user_inspection: None,
        password_management: None,
    };
    let spawn = |script: &str| {
        Process::spawn_at(
            Path::new("/bin/sh"),
            &["-c".into(), script.into()],
            deadline,
            &|| Ok(()),
        )
        .unwrap()
    };
    for (index, (script, expected)) in [
        ("kill -KILL $$", "management_service_terminated"),
        ("exit 0", "management_service_exited"),
        ("echo actor_failed >&2; exit 1", "actor_failed"),
        (
            "echo private_detail >&2; exit 1",
            "management_service_failed",
        ),
        ("exit 1", "account_directory_selection_unknown"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut child = spawn(script);
        if expected == "account_directory_selection_unknown" {
            child.expect_account_directory([1; 32]);
        }
        supervisor.process = Some(child);
        supervisor.service_failure = None;
        supervisor.generation = index as u64 + 1;
        assert!(supervisor.next_wakeup().is_some());
        while supervisor.process.is_some() {
            assert!(Instant::now() < deadline);
            supervisor.observe_service(None).unwrap();
            std::thread::yield_now();
        }
        supervisor.observe_service(None).unwrap();
        assert!(supervisor.next_wakeup().is_none());
        assert_eq!(supervisor.maintenance_list()["last"]["state"], "changed");
        let status = supervisor
            .execute_logged(Action::Status, &mut channel, &reading, &|| Ok(()))
            .unwrap();
        assert_eq!(status["state"], "stopped");
        assert_eq!(status["serviceFailure"], expected);
        let result = supervisor
            .execute_logged(
                Action::Logs(Default::default()),
                &mut channel,
                &reading,
                &|| Ok(()),
            )
            .unwrap();
        let rows = result["entries"].as_array().unwrap();
        assert_eq!(rows.len(), index + 1);
        assert_eq!(rows[0]["action"], "service-exit");
        assert_eq!(rows[0]["code"], expected);
        assert_eq!(rows[0]["generation"], supervisor.generation);
        assert_eq!(rows[0]["level"], "error");
    }
    for action in [Action::Restart, Action::ApproveApplication] {
        let reply = supervisor
            .execute_logged(action, &mut channel, &reading, &|| Ok(()))
            .unwrap();
        assert_eq!(reply["code"], "management_service_stopped");
    }

    // A temporary refusal leaves the same channel available for another probe.
    supervisor.process = Some(spawn(
        "read first; echo control_rejected current_files_busy; read second; echo network_owner_failed >&2; exit 1",
    ));
    supervisor.service_failure = None;
    let busy = supervisor
        .execute_logged(Action::Status, &mut channel, &reading, &|| Ok(()))
        .unwrap();
    assert_eq!(busy["code"], "management_status_busy");
    // The process dies between the initial observation and the status reply.
    supervisor.observe_service(None).unwrap();
    assert!(supervisor.process.is_some());
    let status = supervisor
        .execute_logged(Action::Status, &mut channel, &reading, &|| Ok(()))
        .unwrap();
    assert_eq!(status["state"], "stopped");
    assert_eq!(status["serviceFailure"], "network_owner_failed");
    assert!(supervisor.process.is_none());
    supervisor.close().unwrap();
    supervisor.journal.take().unwrap().close().unwrap();
    std::fs::remove_dir_all(record.with_extension("logs")).unwrap();
}
