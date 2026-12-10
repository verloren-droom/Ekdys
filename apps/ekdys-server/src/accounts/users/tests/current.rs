use super::*;
use crate::test_support::current::serve_with_fault;
pub(super) use crate::test_support::current::{serve_mailbox, serve_with};
use crate::{current::Authority, test_support::peer_pki::Pki};
use ekdys_peer::{
    Control, Listener, Service,
    current::{Client, SCOPE},
};
use std::net::{Ipv4Addr, SocketAddrV4};

#[test]
fn lost_budget_completion_retires_owner_keeps_reservation_and_requires_fresh_activation() {
    let pki = Pki::new();
    let directory = Directory::new();
    let state_directory = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "unknown@example.test",
        &control,
    );
    let selected = owner.current_selection(&control).unwrap();
    let directory_hash = owner.selection().unwrap().record_hash;
    let before = fs::read(budget::budget_path(&directory)).unwrap();
    let mut authority = Authority::initialize(
        &state_directory.path(),
        selected,
        Zeroizing::new([0x58; 32]),
        &|| Ok(()),
    )
    .unwrap();
    serve_with_fault(&mut authority, &pki, true, |client| {
        owner.bind_current_authority(client, &control).unwrap();
        assert_eq!(
            owner.login(&id, &password, Instant::now(), &control).err(),
            Some("user_login_budget_unknown")
        );
        assert_eq!(owner.selection().err(), Some("user_directory_retired"));
    });
    owner.close().unwrap();
    assert_ne!(fs::read(budget::budget_path(&directory)).unwrap(), before);
    let state = authority.state().unwrap();
    assert!(state.pending.is_none());
    assert_eq!(state.selection.revision, selected.revision + 1);
    let mut owner = directory.open(&directory_hash, &control);
    let current = owner.current_selection(&control).unwrap();
    assert_eq!(current.hash, state.selection.hash);
    authority
        .activate(state.generation, current, &|| Ok(()))
        .unwrap();
    serve_with(&mut authority, &pki, |client| {
        owner.bind_current_authority(client, &control).unwrap();
        owner
            .login(&id, &password, Instant::now(), &control)
            .unwrap()
            .logout();
    });
    assert_eq!(
        authority.state().unwrap().selection.revision,
        selected.revision + 2
    );
    owner.close().unwrap();
    authority.close().unwrap();
}

#[test]
fn restored_pre_deletion_directory_cannot_reactivate_the_account() {
    let pki = Pki::new();
    let directory = Directory::new();
    let state = Directory::new();
    let stopped = AtomicBool::new(false);
    let control = control(&stopped);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "restore@example.test",
        &control,
    );
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let backup = fs::read(directory.path()).unwrap();
    let budget_path = budget::budget_path(&directory);
    let budget_backup = fs::read(&budget_path).unwrap();
    let backup_hash = owner.selection().unwrap().record_hash;
    let original = owner.current_selection(&control).unwrap();
    let mut authority =
        Authority::initialize(&state.path(), original, Zeroizing::new([0x62; 32]), &|| {
            Ok(())
        })
        .unwrap();
    serve_mailbox(&mut authority, &pki, |client| {
        owner.bind_current_authority(client, &control).unwrap();
        owner
            .begin_account_deletion(
                &mut session,
                &id,
                &password,
                &control,
                |_| Ok(()),
                |_| Ok(()),
            )
            .unwrap();
        owner
            .complete_account_deletion(&id, &control, |_| Ok(()), |_| Ok(()))
            .unwrap();
    });
    owner.close().unwrap();
    fs::write(directory.path(), backup).unwrap();
    fs::write(budget_path, budget_backup).unwrap();
    let mut restored = directory.open(&backup_hash, &control);
    let stale = restored.current_selection(&control).unwrap();
    assert_eq!(stale.hash, original.hash);
    let generation = authority.state().unwrap().generation;
    assert_eq!(
        authority.activate(generation, stale, &|| Ok(())),
        Err("current_selection_rejected")
    );
    serve_mailbox(&mut authority, &pki, |client| {
        assert_eq!(
            restored.bind_current_authority(client, &control),
            Err("current_rejected")
        );
        assert_eq!(
            restored
                .login(&id, &password, Instant::now(), &control)
                .err(),
            Some("user_directory_retired")
        );
    });
    restored.close().unwrap();
    authority.close().unwrap();
}

#[test]
fn budget_only_rollback_cannot_reactivate_and_durable_current_copy_recovers() {
    let pki = Pki::new();
    let directory = Directory::new();
    let state_directory = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "budget@example.test",
        &control,
    );
    let directory_hash = owner.selection().unwrap().record_hash;
    let initial = owner.current_selection(&control).unwrap();
    let old_budget = fs::read(budget::budget_path(&directory)).unwrap();
    let mut authority = Authority::initialize(
        &state_directory.path(),
        initial,
        Zeroizing::new([0x59; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let accepted = serve_with(&mut authority, &pki, |client| {
        owner.bind_current_authority(client, &control).unwrap();
        assert_eq!(
            owner.login(&id, "invalid", Instant::now(), &control).err(),
            Some("account_unauthorized")
        );
        let accepted = owner.current_selection(&control).unwrap();
        assert_eq!(accepted.revision, initial.revision + 1);
        assert_ne!(accepted.hash, initial.hash);
        assert_eq!(owner.selection().unwrap().record_hash, directory_hash);
        accepted
    });
    owner.close().unwrap();
    assert_eq!(authority.state().unwrap().selection, accepted);
    let current_budget = fs::read(budget::budget_path(&directory)).unwrap();
    assert_ne!(current_budget, old_budget);
    fs::write(budget::budget_path(&directory), &old_budget).unwrap();
    let mut reopened = directory.open(&directory_hash, &control);
    let rolled = reopened.current_selection(&control).unwrap();
    assert_eq!(rolled.hash, initial.hash);
    assert_eq!(
        authority.activate(1, rolled, &|| Ok(())),
        Err("current_selection_rejected")
    );
    serve_with(&mut authority, &pki, |client| {
        assert_eq!(
            reopened.bind_current_authority(client, &control),
            Err("current_rejected")
        );
    });
    assert_eq!(reopened.selection().err(), Some("user_directory_retired"));
    reopened.close().unwrap();
    // Explicit restoration uses the exact retained current ciphertext, never
    // creates/reset a ledger or learns the expected state from a rolled copy.
    fs::write(budget::budget_path(&directory), current_budget).unwrap();
    let mut recovered = directory.open(&directory_hash, &control);
    let selected = recovered.current_selection(&control).unwrap();
    assert_eq!(selected.hash, accepted.hash);
    authority.activate(1, selected, &|| Ok(())).unwrap();
    serve_with(&mut authority, &pki, |client| {
        recovered.bind_current_authority(client, &control).unwrap();
        recovered
            .login(&id, &password, Instant::now(), &control)
            .unwrap()
            .logout();
    });
    assert_eq!(
        authority.state().unwrap().selection,
        recovered.active().unwrap().current_selection().unwrap()
    );
    recovered.close().unwrap();
    authority.close().unwrap();
}

#[test]
fn bound_directory_commits_through_original_owner_and_rejects_old_activation() {
    let pki = Pki::new();
    let directory = Directory::new();
    let state_dir = Directory::new();
    let stop = AtomicBool::new(false);
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let old = owner.active().unwrap().current_selection().unwrap();
    let mut authority =
        Authority::initialize(&state_dir.path(), old, Zeroizing::new([9; 32]), &|| Ok(())).unwrap();
    let network = Control::new(Instant::now(), &|| false);
    let listener = Listener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0), &network).unwrap();
    let address = listener.local_addr().unwrap();
    let client = Client::new(
        &pki.pair(0, 1, SCOPE),
        address,
        "peer.ekdys.test",
        &pki.pin(1),
    )
    .unwrap();
    let pair = pki.pair(1, 0, SCOPE);
    let final_hash = std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            let cancelled = || stop.load(Ordering::Acquire);
            let service_control = Control::new(Instant::now(), &cancelled);
            let mut service = Service::new(listener, pair, &service_control);
            let mut last_hash = authority.record_hash().unwrap();
            for _ in 0..256 {
                if cancelled() {
                    break;
                }
                let result =
                    authority.serve(&mut service, &Control::new(Instant::now(), &cancelled));
                if cancelled() {
                    break;
                }
                result.unwrap();
                last_hash = authority.record_hash().unwrap();
            }
            service.close().unwrap();
            last_hash
        });
        owner.bind_current_authority(client, &control).unwrap();
        let (id, password) = activate(
            &mut owner,
            &mut Mail::new(),
            "current@example.test",
            &control,
        );
        let mut session = owner
            .login(&id, &password, Instant::now(), &control)
            .unwrap();
        owner
            .with_session(&mut session, &control, |_, current| current())
            .unwrap();
        session.logout();
        stop.store(true, Ordering::Release);
        server.join().unwrap()
    });
    let accepted = owner.active().unwrap().current_selection().unwrap();
    assert_eq!(authority.state().unwrap().selection, accepted);
    assert!(authority.state().unwrap().pending.is_none());
    let mut fresh = accepted;
    fresh.instance = [17; 32];
    authority.activate(1, fresh, &|| Ok(())).unwrap();
    let request =
        ekdys_peer::current::Request::new(accepted, ekdys_peer::current::Operation::Check, None)
            .unwrap();
    let response = authority.respond(request.bytes(), &|| Ok(())).unwrap();
    assert_eq!(request.verify(&response), Err("current_rejected"));
    assert_ne!(final_hash, authority.record_hash().unwrap());
    authority.close().unwrap();
    // No authority listener: the bound owner fails closed and destroys its local session state.
    assert_eq!(owner.require_current(&control), Err("current_unavailable"));
    assert_eq!(owner.selection().err(), Some("user_directory_retired"));
    owner.close().unwrap();
}

#[test]
fn administrator_inspection_changes_live_admission_and_only_releases_selected_user_details() {
    use ekdys_peer::admission::{Change, Rejection, Rules};
    let pki = Pki::new();
    let directory = Directory::new();
    let state = Directory::new();
    let cancelled = AtomicBool::new(false);
    let control = control(&cancelled);
    let mut owner = directory.init(&control);
    let (id, _) = activate(
        &mut owner,
        &mut Mail::new(),
        "network@example.test",
        &control,
    );
    let selection = owner.current_selection(&control).unwrap();
    let admission = owner.connection_admission().unwrap();
    let mut authority = Authority::initialize(
        &state.path(),
        selection,
        Zeroizing::new([0x37; 32]),
        &|| Ok(()),
    )
    .unwrap();
    serve_mailbox(&mut authority, &pki, |client| {
        let inspection = UserInspection::new(
            directory.path(),
            selection.deployment,
            selection.instance,
            key(),
            client,
        )
        .unwrap();
        let details = inspection.user_details(&id, &|| Ok(())).unwrap();
        assert_eq!(details["email"], "network@example.test");
        assert!(details["connections"].is_null());
        let scope = inspection
            .network_policy(&Change::Read, &|| Ok(()))
            .unwrap()["scope"]
            .as_str()
            .unwrap()
            .to_owned();
        let change = Change::Set {
            scope: scope.clone(),
            revision: 0,
            rules: Rules {
                deny: vec!["127.0.0.1".to_owned().try_into().unwrap()],
                ..Default::default()
            },
        };
        assert!(
            inspection
                .network_policy(&change, &|| Err("account_unauthorized"))
                .is_err()
        );
        let held = admission.acquire(Ipv4Addr::LOCALHOST).unwrap();
        assert_eq!(
            inspection.network_policy(&change, &|| Ok(())).unwrap()["revision"],
            1
        );
        assert!(matches!(
            admission.acquire(Ipv4Addr::LOCALHOST),
            Err(Rejection::Address)
        ));
        assert_eq!(
            inspection.network_policy(&change, &|| Ok(())),
            Err("network_policy_changed")
        );
        drop(held);
        inspection
            .network_policy(
                &Change::Set {
                    scope,
                    revision: 1,
                    rules: Rules::default(),
                },
                &|| Ok(()),
            )
            .unwrap();
        assert!(admission.acquire(Ipv4Addr::LOCALHOST).is_ok());
    });
    authority.close().unwrap();
}
