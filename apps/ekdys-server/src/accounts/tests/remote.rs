use super::*;
use crate::{
    current::Authority,
    test_support::{current::serve_with, peer_pki::Pki},
};
use ekdys_peer::{
    Control, Listener,
    account::{management, password::UserSelection},
};
use std::{sync::atomic::AtomicBool, time::Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    Password,
    Confirmation,
    Revoked,
    LostResult,
}

fn journey(action: management::Action, fault: Fault) {
    let directory = Directory::new();
    let state = Directory::new();
    let original = initialized(&directory);
    let owner = plan(original["recordHash"].as_str())
        .open(&directory.path(), key(), &|| Ok(()))
        .unwrap();
    let selected = owner.current_selection();
    let user = UserSelection::new(
        &encode_hex(&selected.instance),
        &encode_hex(&selected.deployment),
        owner.id(),
    )
    .unwrap();
    let mut authority = Authority::initialize(
        &state.path(),
        selected,
        Zeroizing::new([73; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let pki = Pki::new();
    serve_with(&mut authority, &pki, |client| {
        let owner = owner.bind_current_authority(client, &|| Ok(())).unwrap();
        let stopped = AtomicBool::new(false);
        let cancelled = || stopped.load(Ordering::Acquire);
        let network = Control::new(Instant::now(), &cancelled);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let address = listener.local_addr().unwrap();
        let invoked = Cell::new(0);
        let (server, received) = std::thread::scope(|threads| {
            let peer = threads.spawn(|| {
                let request = management::Request::new(action.clone()).unwrap();
                let confirmation = management::Confirmation::default();
                let password = if fault == Fault::Password {
                    "f".repeat(64)
                } else {
                    original["password"].as_str().unwrap().to_owned()
                };
                let outcome = pki.pair(0, 1, management::SCOPE).converse(
                    address,
                    "peer.ekdys.test",
                    &Control::new(Instant::now(), &|| false),
                    |conversation| {
                        management::execute(
                            conversation,
                            &user,
                            Zeroizing::new(password),
                            &request,
                            |hash| {
                                if fault == Fault::Revoked {
                                    stopped.store(true, Ordering::Release);
                                }
                                Ok(if fault == Fault::Confirmation {
                                    [0; 32]
                                } else {
                                    *hash
                                })
                            },
                            &confirmation,
                        )
                    },
                );
                confirmation.result(outcome)
            });
            let server = owner.serve_management(
                &listener,
                pki.pair(1, 0, management::SCOPE),
                &network,
                |actual, current| {
                    current()?;
                    assert_eq!(actual, action);
                    invoked.set(invoked.get() + 1);
                    if fault == Fault::LostResult {
                        return Err("synthetic_lost_result");
                    }
                    Ok(serde_json::json!({"state":"ready"}))
                },
            );
            (server, peer.join().unwrap())
        });
        match fault {
            Fault::None => {
                let _owner = server.unwrap();
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&received.unwrap()).unwrap()["state"],
                    "ready"
                );
                assert_eq!(invoked.get(), 1);
            }
            Fault::LostResult => {
                assert_eq!(server.err(), Some("account_management_unknown"));
                assert_eq!(received.err(), Some("peer_management_unknown"));
                assert_eq!(invoked.get(), 1);
            }
            _ => {
                assert!(server.is_err());
                assert!(received.is_err());
                assert_eq!(invoked.get(), 0);
            }
        }
    });
    authority.close().unwrap();
}
#[test]
fn administrator_mtls_status_and_confirmed_management_use_original_session() {
    journey(management::Action::Status, Fault::None);
    journey(management::Action::Restart, Fault::None);
}
#[test]
fn unauthenticated_unconfirmed_and_revoked_management_never_dispatches() {
    for fault in [Fault::Password, Fault::Confirmation, Fault::Revoked] {
        journey(management::Action::Restart, fault);
    }
}
#[test]
fn management_lost_result_is_unknown_without_replay() {
    journey(management::Action::Restart, Fault::LostResult);
}
#[test]
fn password_management_handles_receipt_disconnect_without_retiring_listener() {
    use ekdys_peer::account::password::{Credential, LoginName};
    use ekdys_peer::{PasswordClient, PasswordServer, Revocations, Service};
    use std::time::Duration;

    let directory = Directory::new();
    let state = Directory::new();
    let original = initialized(&directory);
    let owner = plan(original["recordHash"].as_str())
        .open(&directory.path(), key(), &|| Ok(()))
        .unwrap();
    let selected = owner.current_selection();
    let user = UserSelection::new(
        &encode_hex(&selected.instance),
        &encode_hex(&selected.deployment),
        owner.id(),
    )
    .unwrap();
    let mut authority = Authority::initialize(
        &state.path(),
        selected,
        Zeroizing::new([73; 32]),
        &|| Ok(()),
    )
    .unwrap();
    let pki = Pki::new();
    crate::test_support::current::serve_mailbox(&mut authority, &pki, |current| {
        let mut owner = Some(owner.bind_current_authority(current, &|| Ok(())).unwrap());
        let network = Control::new(Instant::now(), &|| false);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let address = listener.local_addr().unwrap();
        let mut tls = Zeroizing::new(vec![127, 0, 0, 1]);
        let material = [pki.chain(1), &*pki.key(1)];
        for value in material {
            tls.extend_from_slice(&(value.len() as u32).to_be_bytes());
        }
        for value in material {
            tls.extend_from_slice(value);
        }
        let transport = PasswordServer::read_local(&mut tls.as_slice()).unwrap();
        let mut service = Service::supervised_management_password(
            listener,
            transport,
            Instant::now() + Duration::from_secs(15),
            &|| false,
            4,
        )
        .unwrap();
        let client = PasswordClient::management(
            &pki.pin(1),
            &pki.root,
            Revocations::new(&crate::test_support::peer_pki::hash(&pki.crls), &pki.crls).unwrap(),
        )
        .unwrap();
        let key = Zeroizing::new([51; 32]);
        let page = "a".repeat(12 * 1024);
        let read = management::Action::Participant(management::Participant::Call {
            package: "ab".repeat(32),
            generation: 1,
            value: "read".into(),
            attachment: true,
        });
        for (action, failure) in [
            (management::Action::Restart, Some("peer_transport_failed")),
            (management::Action::Status, Some("peer_payload_too_large")),
            (management::Action::Status, None),
            (read.clone(), None),
        ] {
            let request = management::Request::new(action.clone()).unwrap();
            std::thread::scope(|scope| {
                let remote = scope.spawn(|| {
                    let confirmation = management::Confirmation::default();
                    let network = Control::new(Instant::now(), &|| false);
                    let result = client.converse(address, "peer.ekdys.test", &network, |wire| {
                        let credential = if action == read {
                            Credential::Resume(management::participant_key(&key))
                        } else {
                            Credential::Remember(
                                Zeroizing::new(original["password"].as_str().unwrap().to_owned()),
                                key.clone(),
                            )
                        };
                        management::execute_public(
                            wire,
                            &LoginName::Subject(user.clone()),
                            credential,
                            &request,
                            |hash| Ok(*hash),
                            &confirmation,
                        )
                    });
                    confirmation.result(result)
                });
                let outcome = AdministratorOwner::serve_management_next(
                    &mut owner,
                    &mut service,
                    |actual, current| {
                        current()?;
                        assert_eq!(actual, action);
                        if let Some(code) = failure {
                            Err(code)
                        } else if actual == read {
                            Ok(serde_json::json!({"state":"read","value":page}))
                        } else {
                            Ok(serde_json::json!({"state":"ready"}))
                        }
                    },
                );
                if let Some("peer_payload_too_large") = failure {
                    assert_eq!(outcome, Err("peer_payload_too_large"));
                    assert!(remote.join().unwrap().is_err());
                } else if failure.is_some() {
                    assert_eq!(outcome, Err("account_management_unknown"));
                    assert_eq!(
                        remote.join().unwrap().err(),
                        Some("peer_management_unknown")
                    );
                } else {
                    outcome.unwrap();
                    let result = remote.join().unwrap().unwrap();
                    if action == read {
                        let reply: serde_json::Value = serde_json::from_slice(&result).unwrap();
                        assert_eq!(reply["value"], page);
                    }
                }
                assert!(owner.is_some());
            });
        }
        service.close().unwrap();
    });
    authority.close().unwrap();
}
#[test]
fn plugin_commands_require_the_original_administrator_confirmation() {
    let action = management::Action::Plugin(management::PluginCommand {
        plugin: "dev.test.application".into(),
        value: r#"{"operation":"describe","locale":"en"}"#.into(),
    });
    for fault in [
        Fault::None,
        Fault::Password,
        Fault::Confirmation,
        Fault::Revoked,
    ] {
        journey(action.clone(), fault);
    }
}
#[test]
fn announcement_list_is_read_only_and_create_requires_confirmation() {
    use ekdys_peer::account::announcement::{Change, Style, Trigger};
    journey(management::Action::Announcement(Change::List), Fault::None);
    let create = management::Action::Announcement(Change::Create {
        style: Style::Dialog,
        text: "fixture".into(),
        trigger: Trigger::FirstConnection,
        at: None,
        recipients: None,
        title: "Fixture title".into(),
    });
    journey(create.clone(), Fault::Confirmation);
    journey(create, Fault::Revoked);
}
#[test]
fn management_rejects_ordinary_account_scope_before_accepting() {
    let directory = Directory::new();
    let original = initialized(&directory);
    let owner = plan(original["recordHash"].as_str())
        .open(&directory.path(), key(), &|| Ok(()))
        .unwrap();
    let network = Control::new(Instant::now(), &|| false);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    assert_eq!(
        owner
            .serve_management(
                &listener,
                Pki::new().pair(1, 0, ekdys_peer::account::password::SCOPE),
                &network,
                |_, _| panic!("ordinary scope dispatched")
            )
            .err(),
        Some("peer_scope_mismatch")
    );
}
