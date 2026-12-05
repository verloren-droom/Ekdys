use super::*;
use crate::test_support::peer_pki::Pki;
use ekdys_peer::{
    Control, Listener,
    account::{password::UserSelection, rotation as protocol},
};

fn exchange<T: Send>(
    owner: &mut UserDirectory,
    selected: &UserSelection,
    control: &MailControl<'_>,
    client: impl FnOnce(&mut ekdys_peer::Conversation<'_, '_>) -> Result<T, &'static str> + Send,
    observe: impl FnMut(
        &ekdys_peer::account::Candidate,
        PasswordChangePhase,
    ) -> Result<(), &'static str>,
) -> (Result<(), &'static str>, Result<T, &'static str>) {
    let pki = Pki::new();
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::scope(|threads| {
        let client = threads.spawn(|| {
            let stopped = || false;
            let network = Control::new(Instant::now(), &stopped);
            pki.pair(0, 1, protocol::SCOPE)
                .converse(address, "peer.ekdys.test", &network, client)
        });
        let result = owner.serve_password_rotation(
            &listener,
            pki.pair(1, 0, protocol::SCOPE),
            selected,
            &network,
            control,
            observe,
        );
        (result, client.join().unwrap())
    })
}
#[test]
fn remote_password_rotation_revokes_old_password_and_device_sessions_and_restores_new_login() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "remote-rotation@example.test",
        &control,
    );
    let (other, other_password) = activate(
        &mut owner,
        &mut Mail::new(),
        "other-rotation@example.test",
        &control,
    );
    let mut old = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let mut other = owner
        .login(&other, &other_password, Instant::now(), &control)
        .unwrap();
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let pair = Ed25519KeyPair::from_seed_unchecked(&[68; 32]).unwrap();
    let key = encode_hex(pair.public_key().as_ref());
    let challenge = owner
        .prepare_device_registration(&mut old, &key, &control)
        .unwrap();
    let proof = pair.sign(challenge.message());
    let prepared = challenge.prove(proof.as_ref().try_into().unwrap()).unwrap();
    let hash = prepared.candidate().record_hash().to_owned();
    prepared.commit(&hash).unwrap();
    let challenge = owner
        .prepare_device_login(&id, 1, &key, Instant::now(), &control)
        .unwrap();
    let proof = pair.sign(challenge.message());
    let mut device = challenge
        .authenticate(&mut owner, proof.as_ref().try_into().unwrap())
        .unwrap();
    let selected = owner.select_user(&id, &control).unwrap();
    let confirmation = protocol::Confirmation::default();
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |conversation| {
            protocol::rotate(
                conversation,
                &selected,
                secret(&password),
                |c| Ok(c.hash),
                &confirmation,
            )
        },
        |_, _| Ok(()),
    );
    assert_eq!(server, Ok(()));
    let receipt = confirmation.result(client).unwrap();
    let mut delivery = Zeroizing::new(Vec::new());
    receipt.deliver(&mut *delivery).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&delivery).unwrap();
    assert_eq!(value["id"], id);
    assert_eq!(value["revokesAllDevices"], true);
    let next = value["password"].as_str().unwrap();
    assert_ne!(next, password.as_str());
    assert_eq!(
        owner.with_session(&mut old, &control, |_, current| current()),
        Err("account_session_revoked")
    );
    assert_eq!(
        owner.with_session(&mut device, &control, |_, current| current()),
        Err("account_session_revoked")
    );
    owner
        .with_session(&mut other, &control, |_, current| current())
        .unwrap();
    assert!(matches!(
        owner.login(&id, &password, Instant::now(), &control),
        Err("account_unauthorized")
    ));
    let mut fresh = owner.login(&id, next, Instant::now(), &control).unwrap();
    owner
        .with_session(&mut fresh, &control, |_, current| current())
        .unwrap();
    let challenge = owner
        .prepare_device_registration(&mut fresh, &key, &control)
        .unwrap();
    let proof = pair.sign(challenge.message());
    let prepared = challenge.prove(proof.as_ref().try_into().unwrap()).unwrap();
    assert_eq!(prepared.generation(), 2);
    let hash = prepared.candidate().record_hash().to_owned();
    prepared.commit(&hash).unwrap();
    owner.close().unwrap();
}
#[test]
fn remote_password_rotation_rejects_confirmation_then_preserves_unknown_commit_without_replay() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "reject-rotation@example.test",
        &control,
    );
    let selected = owner.select_user(&id, &control).unwrap();
    let original = fs::read(directory.path()).unwrap();
    let confirmation = protocol::Confirmation::default();
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |c| {
            protocol::rotate(
                c,
                &selected,
                secret(&password),
                |_| Ok([0; 32]),
                &confirmation,
            )
        },
        |_, _| Ok(()),
    );
    assert!(server.is_err());
    assert!(matches!(
        confirmation.result(client),
        Err("peer_account_rotation_confirmation")
    ));
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let confirmation = protocol::Confirmation::default();
    let mut saved = None;
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |c| {
            protocol::rotate(
                c,
                &selected,
                secret(&password),
                |v| Ok(v.hash),
                &confirmation,
            )
        },
        |candidate, phase| {
            saved = Some(candidate.clone());
            if matches!(phase, PasswordChangePhase::Committed) {
                Err("synthetic_receipt_lost")
            } else {
                Ok(())
            }
        },
    );
    assert_eq!(server, Err("user_password_rotation_unknown"));
    assert!(matches!(
        confirmation.result(client),
        Err("peer_account_password_rotation_unknown")
    ));
    let candidate = saved.unwrap();
    assert_ne!(fs::read(directory.path()).unwrap(), original);
    owner.close().unwrap();
    let mut fresh = directory.open(&encode_hex(&candidate.hash), &control);
    assert!(matches!(
        fresh.login(&id, &password, Instant::now(), &control),
        Err("account_unauthorized")
    ));
    assert_eq!(
        fresh.selection().unwrap().record_hash(),
        encode_hex(&candidate.hash)
    );
    fresh.close().unwrap();
}
#[test]
fn password_rotation_publication_rechecks_network_after_candidate_sync_and_before_secret_delivery()
{
    for fail_at in [2, 5] {
        let directory = Directory::new();
        let cancel = AtomicBool::new(false);
        let control = control(&cancel);
        let mut owner = directory.init(&control);
        let (id, password) = activate(
            &mut owner,
            &mut Mail::new(),
            "guard-rotation@example.test",
            &control,
        );
        let original = fs::read(directory.path()).unwrap();
        let original_hash = owner.selection().unwrap().record_hash().to_owned();
        let mut session = owner
            .login(&id, &password, Instant::now(), &control)
            .unwrap();
        let prepared = owner
            .prepare_password_rotation(&mut session, &password, &control)
            .unwrap();
        let hash = prepared.candidate().record_hash().to_owned();
        let calls = std::cell::Cell::new(0);
        let mut output = Vec::new();
        assert!(
            prepared
                .commit_guarded(&hash, &mut output, &|| {
                    calls.set(calls.get() + 1);
                    if calls.get() >= fail_at {
                        Err("synthetic_network_lost")
                    } else {
                        Ok(())
                    }
                })
                .is_err()
        );
        assert!(calls.get() >= fail_at);
        assert!(output.is_empty());
        assert!(matches!(owner.selection(), Err("user_directory_retired")));
        owner.close().unwrap();
        let committed = fs::read(directory.path()).unwrap() != original;
        assert_eq!(committed, fail_at == 5);
        let mut fresh = directory.open(if committed { &hash } else { &original_hash }, &control);
        let result = fresh.login(&id, &password, Instant::now(), &control);
        assert_eq!(result.is_ok(), !committed);
        fresh.close().unwrap();
    }
}

#[test]
fn remote_password_rotation_client_rejects_changed_truncated_or_invalid_secret_receipt() {
    use ekdys_peer::account::password;
    let pki = Pki::new();
    let selected = UserSelection::new(
        &"1".repeat(64),
        &"2".repeat(64),
        &format!("user:{}", "3".repeat(32)),
    )
    .unwrap();
    let candidate = ekdys_peer::account::Candidate {
        hash: [4; 32],
        revision: 7,
    };
    for scenario in ["candidate", "truncated", "password"] {
        let stopped = || false;
        let network = Control::new(Instant::now(), &stopped);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::scope(|threads| {
            let server = threads.spawn(|| {
                let stopped = || false;
                let network = Control::new(Instant::now(), &stopped);
                listener.converse(pki.pair(1, 0, protocol::SCOPE), &network, |c| {
                    assert_eq!(*c.receive()?, selected.to_bytes()?);
                    c.send(&password::challenge(&selected, &c.account_binding()?)?)?;
                    assert_eq!(&*c.receive()?, &vec![b'a'; 64]);
                    c.send(&password::identity(&selected)?)?;
                    assert_eq!(*c.receive()?, [6]);
                    c.send(&candidate.bytes()?)?;
                    assert_eq!(c.receive()?.as_slice(), candidate.hash);
                    let mut response = Zeroizing::new(candidate.bytes()?);
                    response.extend_from_slice(&[b'b'; 64]);
                    match scenario {
                        "candidate" => response[39] ^= 1,
                        "truncated" => {
                            response.pop();
                        }
                        "password" => response[40] = b'Z',
                        _ => unreachable!(),
                    }
                    c.send(&response)
                })
            });
            let confirmation = protocol::Confirmation::default();
            let result = pki.pair(0, 1, protocol::SCOPE).converse(
                address,
                "peer.ekdys.test",
                &network,
                |c| {
                    protocol::rotate(
                        c,
                        &selected,
                        secret(&"a".repeat(64)),
                        |v| Ok(v.hash),
                        &confirmation,
                    )
                },
            );
            assert!(matches!(
                confirmation.result(result),
                Err("peer_account_password_rotation_unknown")
            ));
            assert!(server.join().unwrap().is_err());
        });
    }
}
