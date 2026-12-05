use super::*;
use crate::test_support::peer_pki::Pki;
use ekdys_peer::{
    Control, Listener,
    account::{devices as protocol, password::UserSelection},
};
use ring::signature::{Ed25519KeyPair, KeyPair};

fn exchange<T: Send>(
    owner: &mut UserDirectory,
    selected: &UserSelection,
    control: &MailControl<'_>,
    client: impl FnOnce(&mut ekdys_peer::Conversation<'_, '_>) -> Result<T, &'static str> + Send,
    observe: impl FnMut(&protocol::Candidate, DeviceChangePhase) -> Result<(), &'static str>,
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
        let server = owner.serve_device_management(
            &listener,
            pki.pair(1, 0, protocol::SCOPE),
            selected,
            &network,
            control,
            observe,
        );
        (server, client.join().unwrap())
    })
}
fn change(
    conversation: &mut ekdys_peer::Conversation<'_, '_>,
    selected: &UserSelection,
    password: &str,
    request: protocol::Request,
    signer: &Ed25519KeyPair,
    confirm: impl FnOnce(&protocol::Candidate) -> Result<[u8; 32], &'static str>,
    confirmation: &protocol::Confirmation,
) -> Result<protocol::Candidate, &'static str> {
    protocol::manage(
        conversation,
        protocol::Change {
            selected,
            password: secret(password),
            request,
        },
        |message| Ok(signer.sign(message).as_ref().try_into().unwrap()),
        confirm,
        confirmation,
    )
}
#[test]
fn remote_device_management_enrolls_revokes_and_reenrolls_without_reviving_old_sessions() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "remote-devices@example.test",
        &control,
    );
    let selected = owner.select_user(&id, &control).unwrap();
    let pair = Ed25519KeyPair::from_seed_unchecked(&[45; 32]).unwrap();
    let key: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();
    let confirmation = protocol::Confirmation::default();
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |conversation| {
            change(
                conversation,
                &selected,
                &password,
                protocol::Request::Register(key),
                &pair,
                |candidate| Ok(candidate.hash),
                &confirmation,
            )
        },
        |_, _| Ok(()),
    );
    assert_eq!(server, Ok(()));
    let first = confirmation.result(client).unwrap();
    let login = owner
        .prepare_device_login(
            &id,
            first.generation,
            &encode_hex(&key),
            Instant::now(),
            &control,
        )
        .unwrap();
    let signature = pair.sign(login.message());
    let mut old = login
        .authenticate(&mut owner, signature.as_ref().try_into().unwrap())
        .unwrap();
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |conversation| {
            change(
                conversation,
                &selected,
                &password,
                protocol::Request::Revoke(first.generation),
                &pair,
                |candidate| Ok(candidate.hash),
                &protocol::Confirmation::default(),
            )
        },
        |_, _| Ok(()),
    );
    assert_eq!(server, Ok(()));
    assert!(client.is_ok());
    assert_eq!(
        owner.with_session(&mut old, &control, |_, current| current()),
        Err("account_session_revoked")
    );
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |conversation| {
            change(
                conversation,
                &selected,
                &password,
                protocol::Request::Register(key),
                &pair,
                |candidate| Ok(candidate.hash),
                &protocol::Confirmation::default(),
            )
        },
        |_, _| Ok(()),
    );
    assert_eq!(server, Ok(()));
    let next = client.unwrap();
    assert!(next.generation > first.generation);
    assert!(
        owner
            .prepare_device_login(
                &id,
                first.generation,
                &encode_hex(&key),
                Instant::now(),
                &control
            )
            .is_err()
    );
    let login = owner
        .prepare_device_login(
            &id,
            next.generation,
            &encode_hex(&key),
            Instant::now(),
            &control,
        )
        .unwrap();
    let signature = pair.sign(login.message());
    let mut fresh = login
        .authenticate(&mut owner, signature.as_ref().try_into().unwrap())
        .unwrap();
    owner
        .with_session(&mut fresh, &control, |_, current| current())
        .unwrap();
    owner.close().unwrap();
}

#[test]
fn remote_device_management_rejects_bad_proof_and_confirmation_then_retains_unknown_commit() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "reject-devices@example.test",
        &control,
    );
    let selected = owner.select_user(&id, &control).unwrap();
    let pair = Ed25519KeyPair::from_seed_unchecked(&[46; 32]).unwrap();
    let wrong = Ed25519KeyPair::from_seed_unchecked(&[47; 32]).unwrap();
    let key: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();
    let original = fs::read(directory.path()).unwrap();
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |conversation| {
            change(
                conversation,
                &selected,
                &password,
                protocol::Request::Register(key),
                &wrong,
                |c| Ok(c.hash),
                &protocol::Confirmation::default(),
            )
        },
        |_, _| Ok(()),
    );
    assert_eq!(server, Err("account_unauthorized"));
    assert!(client.is_err());
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |conversation| {
            change(
                conversation,
                &selected,
                &password,
                protocol::Request::Register(key),
                &pair,
                |_| Ok([0; 32]),
                &protocol::Confirmation::default(),
            )
        },
        |_, _| Ok(()),
    );
    assert!(server.is_err());
    assert_eq!(client, Err("peer_account_device_confirmation"));
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    let confirmation = protocol::Confirmation::default();
    let mut candidate = None;
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |conversation| {
            change(
                conversation,
                &selected,
                &password,
                protocol::Request::Register(key),
                &pair,
                |c| Ok(c.hash),
                &confirmation,
            )
        },
        |c, phase| {
            candidate = Some(c.clone());
            if matches!(phase, DeviceChangePhase::Committed) {
                Err("synthetic_receipt_lost")
            } else {
                Ok(())
            }
        },
    );
    assert_eq!(server, Err("user_devices_unknown"));
    assert_eq!(
        confirmation.result(client),
        Err("peer_account_device_change_unknown")
    );
    let candidate = candidate.unwrap();
    assert_ne!(fs::read(directory.path()).unwrap(), original);
    owner.close().unwrap();
    let mut owner = directory.open(&encode_hex(&candidate.hash), &control);
    let selected = owner.select_user(&id, &control).unwrap();
    let (server, client) = exchange(
        &mut owner,
        &selected,
        &control,
        |conversation| {
            change(
                conversation,
                &selected,
                &password,
                protocol::Request::Revoke(candidate.generation),
                &pair,
                |c| Ok(c.hash),
                &protocol::Confirmation::default(),
            )
        },
        |_, _| Ok(()),
    );
    assert_eq!(server, Ok(()));
    assert!(client.is_ok());
    owner.close().unwrap();
}

#[test]
fn remote_enrollment_proof_rejects_local_purpose_other_connection_and_other_identity() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "proof-devices@example.test",
        &control,
    );
    let selected = owner.select_user(&id, &control).unwrap();
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let pair = Ed25519KeyPair::from_seed_unchecked(&[48; 32]).unwrap();
    let key: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();
    for case in ["local", "connection", "valid"] {
        let enrollment = owner
            .prepare_device_registration(&mut session, &encode_hex(&key), &control)
            .unwrap();
        let message = enrollment.remote_message(&[1; 32]).unwrap();
        let device = protocol::check_enrollment(&message, &selected, &key, &[1; 32]).unwrap();
        assert!(device.generation > 0);
        let mut other = selected.clone();
        other.user = [3; 16];
        assert!(protocol::check_enrollment(&message, &other, &key, &[1; 32]).is_err());
        assert!(protocol::check_enrollment(&message, &selected, &[9; 32], &[1; 32]).is_err());
        let signature = pair.sign(if case == "local" {
            enrollment.message()
        } else {
            &message
        });
        let prepared = enrollment.prove_remote(
            if case == "connection" {
                &[2; 32]
            } else {
                &[1; 32]
            },
            signature.as_ref().try_into().unwrap(),
        );
        if case == "valid" {
            let prepared = prepared.unwrap();
            let hash = prepared.candidate().record_hash().to_owned();
            prepared.commit(&hash).unwrap();
        } else {
            assert!(matches!(prepared, Err("account_unauthorized")));
        }
    }
    owner.close().unwrap();
}

#[test]
fn remote_device_publication_rechecks_the_original_network_guard_after_candidate_sync() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "guard-devices@example.test",
        &control,
    );
    let original = fs::read(directory.path()).unwrap();
    let hash = owner.selection().unwrap().record_hash().to_owned();
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let pair = Ed25519KeyPair::from_seed_unchecked(&[49; 32]).unwrap();
    let enrollment = owner
        .prepare_device_registration(
            &mut session,
            &encode_hex(pair.public_key().as_ref()),
            &control,
        )
        .unwrap();
    let message = enrollment.remote_message(&[1; 32]).unwrap();
    let signature = pair.sign(&message);
    let prepared = enrollment
        .prove_remote(&[1; 32], signature.as_ref().try_into().unwrap())
        .unwrap();
    let candidate = prepared.candidate().record_hash().to_owned();
    let checks = std::cell::Cell::new(0);
    assert!(matches!(
        prepared.commit_guarded(&candidate, &|| {
            checks.set(checks.get() + 1);
            if checks.get() >= 2 {
                Err("synthetic_supervisor_lost")
            } else {
                Ok(())
            }
        }),
        Err("synthetic_supervisor_lost")
    ));
    assert!(checks.get() >= 2);
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    assert!(matches!(owner.selection(), Err("user_directory_retired")));
    owner.close().unwrap();
    let mut fresh = directory.open(&hash, &control);
    let mut session = fresh
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    fresh
        .with_session(&mut session, &control, |_, current| current())
        .unwrap();
    fresh.close().unwrap();
}
