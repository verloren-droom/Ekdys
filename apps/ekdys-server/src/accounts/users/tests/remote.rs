//! Real TLS and the original directory; faults must permit fresh legal recovery.
use super::devices::{enroll, public, signer};
use super::*;
use crate::test_support::peer_pki::Pki;
use ekdys_peer::{
    Control, Conversation, Listener,
    account::{
        DeviceSelection,
        session::{self as protocol, SCOPE},
    },
};
use ring::signature::Ed25519KeyPair;

fn setup(
    owner: &mut UserDirectory,
    control: &MailControl<'_>,
) -> (String, UserSession, Ed25519KeyPair, u64) {
    let (id, password) = activate(owner, &mut Mail::new(), "remote@example.test", control);
    let mut password = owner
        .login(&id, &password, Instant::now(), control)
        .unwrap();
    let signer = signer(47);
    let generation = enroll(owner, &mut password, &signer, control);
    (id, password, signer, generation)
}
fn sign(pair: &Ed25519KeyPair, message: &[u8]) -> [u8; 64] {
    pair.sign(message).as_ref().try_into().unwrap()
}
fn selection(
    owner: &mut UserDirectory,
    id: &str,
    generation: u64,
    pair: &Ed25519KeyPair,
    control: &MailControl<'_>,
) -> DeviceSelection {
    owner
        .select_device(id, generation, &public(pair), control)
        .unwrap()
}
fn exchange<T: Send>(
    owner: &mut UserDirectory,
    selected: &DeviceSelection,
    pki: &Pki,
    control: &MailControl<'_>,
    operation: impl FnOnce(&mut Conversation<'_, '_>) -> Result<T, &'static str>,
) -> (Result<T, &'static str>, Result<(), &'static str>) {
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    std::thread::scope(|threads| {
        let serving = threads.spawn(|| {
            let stopped = || false;
            let network = Control::new(Instant::now(), &stopped);
            owner.serve_device_session(
                &listener,
                pki.pair(1, 0, SCOPE),
                selected,
                &network,
                control,
            )
        });
        let result = pki.pair(0, 1, SCOPE).converse(
            listener.local_addr().unwrap(),
            "peer.ekdys.test",
            &network,
            operation,
        );
        (result, serving.join().unwrap())
    })
}
fn legal(
    owner: &mut UserDirectory,
    selected: &DeviceSelection,
    pair: &Ed25519KeyPair,
    pki: &Pki,
    control: &MailControl<'_>,
) {
    assert_eq!(
        exchange(owner, selected, pki, control, |conversation| {
            protocol::login(
                conversation,
                selected,
                |message| Ok(sign(pair, message)),
                |session| {
                    for _ in 0..31 {
                        session.whoami()?;
                    }
                    session.logout()?;
                    assert_eq!(session.whoami(), Err("peer_account_session_closed"));
                    Ok(())
                },
            )
        }),
        (Ok(()), Ok(()))
    );
}
#[test]
fn actual_tls_login_full_command_budget_logout_and_new_login() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, _password, pair, generation) = setup(&mut owner, &control);
    let selected = selection(&mut owner, &id, generation, &pair, &control);
    let pki = Pki::new();
    legal(&mut owner, &selected, &pair, &pki, &control);
    legal(&mut owner, &selected, &pair, &pki, &control);
    let hash = owner.selection().unwrap().record_hash().to_string();
    let challenge = owner
        .prepare_device_login(&id, generation, &public(&pair), Instant::now(), &control)
        .unwrap();
    let message = challenge.remote_message(&selected, &[3; 32]).unwrap();
    let proof = sign(&pair, &message);
    let mut session = challenge
        .authenticate_remote(&mut owner, &selected, &[3; 32], &proof)
        .unwrap();
    owner.close().unwrap();
    let mut reopened = directory.open(&hash, &control);
    assert_ne!(
        reopened.authority_instance().unwrap(),
        encode_hex(&selected.instance)
    );
    assert_eq!(
        reopened.with_session(&mut session, &control, |_, current| current()),
        Err("account_session_revoked")
    );
    let selected = selection(&mut reopened, &id, generation, &pair, &control);
    legal(&mut reopened, &selected, &pair, &pki, &control);
    reopened.close().unwrap();
}
#[test]
fn actual_connection_replay_is_rejected_and_new_signing_recovers() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, _password, pair, generation) = setup(&mut owner, &control);
    let selected = selection(&mut owner, &id, generation, &pair, &control);
    let pki = Pki::new();
    let mut previous = [0; 64];
    let mut binding = [0; 32];
    assert_eq!(
        exchange(&mut owner, &selected, &pki, &control, |conversation| {
            binding = conversation.account_binding()?;
            protocol::login(
                conversation,
                &selected,
                |message| {
                    previous = sign(&pair, message);
                    Ok(previous)
                },
                |session| session.logout(),
            )
        }),
        (Ok(()), Ok(()))
    );
    let (client, server) = exchange(&mut owner, &selected, &pki, &control, |conversation| {
        assert_ne!(conversation.account_binding()?, binding);
        protocol::login(
            conversation,
            &selected,
            |_| Ok(previous),
            |session| session.logout(),
        )
    });
    assert!(client.is_err());
    assert_eq!(server, Err("account_unauthorized"));
    legal(&mut owner, &selected, &pair, &pki, &control);
}
#[test]
fn remote_proof_is_not_local_and_binds_selection_challenge_and_connection() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, _password, pair, generation) = setup(&mut owner, &control);
    let selected = selection(&mut owner, &id, generation, &pair, &control);
    for bad in ["local", "connection", "instance", "challenge"] {
        let challenge = owner
            .prepare_device_login(&id, generation, &public(&pair), Instant::now(), &control)
            .unwrap();
        let message = challenge.remote_message(&selected, &[3; 32]).unwrap();
        protocol::check_challenge(&message, &selected, &[3; 32]).unwrap();
        assert!(protocol::check_challenge(&message, &selected, &[4; 32]).is_err());
        let mut changed = selected.clone();
        changed.instance = [9; 32];
        assert!(protocol::check_challenge(&message, &changed, &[3; 32]).is_err());
        let signature = match bad {
            "local" => sign(&pair, challenge.message()),
            "connection" => sign(
                &pair,
                &challenge.remote_message(&selected, &[4; 32]).unwrap(),
            ),
            "instance" => sign(
                &pair,
                &challenge.remote_message(&changed, &[3; 32]).unwrap(),
            ),
            _ => {
                let mut changed = message.clone();
                let index = changed.len() - 33;
                changed[index] ^= 1;
                sign(&pair, &changed)
            }
        };
        assert_eq!(
            challenge
                .authenticate_remote(&mut owner, &selected, &[3; 32], &signature)
                .err(),
            Some("account_unauthorized")
        );
    }
    let challenge = owner
        .prepare_device_login(&id, generation, &public(&pair), Instant::now(), &control)
        .unwrap();
    let message = challenge.remote_message(&selected, &[3; 32]).unwrap();
    let mut session = challenge
        .authenticate_remote(&mut owner, &selected, &[3; 32], &sign(&pair, &message))
        .unwrap();
    assert_eq!(
        owner
            .prepare_device_revocation(&mut session, generation, &control)
            .err()
            .map(|_| "denied"),
        Some("denied")
    );
    // A remote signature is not accepted by the original local login API.
    let challenge = owner
        .prepare_device_login(&id, generation, &public(&pair), Instant::now(), &control)
        .unwrap();
    let message = challenge.remote_message(&selected, &[3; 32]).unwrap();
    assert_eq!(
        challenge
            .authenticate(&mut owner, &sign(&pair, &message))
            .err(),
        Some("account_unauthorized")
    );
}
#[test]
fn pending_remote_proof_and_sessions_stay_revoked_after_same_key_reenrollment() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, mut password, pair, generation) = setup(&mut owner, &control);
    let selected = selection(&mut owner, &id, generation, &pair, &control);
    let pending = owner
        .prepare_device_login(&id, generation, &public(&pair), Instant::now(), &control)
        .unwrap();
    let message = pending.remote_message(&selected, &[3; 32]).unwrap();
    let challenge = owner
        .prepare_device_login(&id, generation, &public(&pair), Instant::now(), &control)
        .unwrap();
    let signature = sign(
        &pair,
        &challenge.remote_message(&selected, &[3; 32]).unwrap(),
    );
    let mut session = challenge
        .authenticate_remote(&mut owner, &selected, &[3; 32], &signature)
        .unwrap();
    let prepared = owner
        .prepare_device_revocation(&mut password, generation, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_string();
    prepared.commit(&hash).unwrap();
    assert_eq!(
        owner.with_session(&mut session, &control, |_, current| current()),
        Err("account_session_revoked")
    );
    let next = enroll(&mut owner, &mut password, &pair, &control);
    assert!(next > generation);
    assert_eq!(
        pending
            .authenticate_remote(&mut owner, &selected, &[3; 32], &sign(&pair, &message))
            .err(),
        Some("account_session_revoked")
    );
    assert_eq!(
        owner
            .select_device(&id, generation, &public(&pair), &control)
            .err()
            .map(|_| "denied"),
        Some("denied")
    );
    let selected = selection(&mut owner, &id, next, &pair, &control);
    legal(&mut owner, &selected, &pair, &Pki::new(), &control);
}
#[test]
fn invalid_network_frames_and_signer_failure_close_only_the_connection_then_recover() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, _password, pair, generation) = setup(&mut owner, &control);
    let selected = selection(&mut owner, &id, generation, &pair, &control);
    let pki = Pki::new();
    for bad in ["signature", "command", "sequence", "overflow", "no-logout"] {
        let (client, server) = exchange(&mut owner, &selected, &pki, &control, |conversation| {
            if bad == "signature" {
                return protocol::login(conversation, &selected, |_| Ok([0; 64]), |_| Ok(()));
            }
            if bad == "no-logout" {
                return protocol::login(
                    conversation,
                    &selected,
                    |message| Ok(sign(&pair, message)),
                    |_| Ok(()),
                );
            }
            conversation.send(&selected.to_bytes()?)?;
            let message = conversation.receive()?;
            protocol::check_challenge(&message, &selected, &conversation.account_binding()?)?;
            conversation.send(&sign(&pair, &message))?;
            assert_eq!(*conversation.receive()?, protocol::identity(&selected)?);
            let invalid = match bad {
                "command" => vec![1, 3],
                "sequence" => vec![0, 1],
                _ => vec![0; 4097],
            };
            conversation.send(&invalid)?;
            conversation.receive().map(|_| ())
        });
        assert!(client.is_err(), "client bad={bad}");
        let expected = match bad {
            "signature" => "account_unauthorized",
            "command" | "sequence" => "peer_account_command_invalid",
            _ => "peer_transport_failed",
        };
        assert_eq!(server, Err(expected), "server bad={bad}");
    }
    legal(&mut owner, &selected, &pair, &pki, &control);
}
#[test]
fn original_deadline_and_cancellation_cannot_release_a_device_signature() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, _password, pair, generation) = setup(&mut owner, &control);
    let selected = selection(&mut owner, &id, generation, &pair, &control);
    let pki = Pki::new();
    let stop = AtomicBool::new(false);
    let cancelled = || stop.load(Ordering::Acquire);
    let network = Control::new(Instant::now(), &cancelled);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let expired = Control::new(Instant::now(), &cancelled).with_deadline(Instant::now());
    assert_eq!(
        pki.pair(0, 1, SCOPE).converse(
            listener.local_addr().unwrap(),
            "peer.ekdys.test",
            &expired,
            |_| -> Result<(), &'static str> { panic!("no callback after deadline") }
        ),
        Err("peer_deadline_exceeded")
    );
    std::thread::scope(|threads| {
        let serving = threads.spawn(|| {
            let stopped = || false;
            let network = Control::new(Instant::now(), &stopped);
            owner.serve_device_session(
                &listener,
                pki.pair(1, 0, SCOPE),
                &selected,
                &network,
                &control,
            )
        });
        let result = pki.pair(0, 1, SCOPE).converse(
            listener.local_addr().unwrap(),
            "peer.ekdys.test",
            &network,
            |conversation| {
                protocol::login(
                    conversation,
                    &selected,
                    |message| {
                        stop.store(true, Ordering::Release);
                        Ok(sign(&pair, message))
                    },
                    |session| session.logout(),
                )
            },
        );
        assert_eq!(result, Err("peer_cancelled"));
        assert_eq!(serving.join().unwrap(), Err("peer_transport_failed"));
    });
    legal(&mut owner, &selected, &pair, &pki, &control);
}
#[test]
fn tls_admission_and_purpose_failures_never_ask_device_to_sign_then_legal_recovery() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, _password, pair, generation) = setup(&mut owner, &control);
    let selected = selection(&mut owner, &id, generation, &pair, &control);
    let pki = Pki::with_intermediate();
    for bad in [
        "client-pin",
        "server-pin",
        "name",
        "scope",
        "root",
        "revoked-intermediate",
    ] {
        let stopped = || false;
        let network = Control::new(Instant::now(), &stopped);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
        let server = pki.pair(1, if bad == "client-pin" { 2 } else { 0 }, SCOPE);
        let client = match bad {
            "root" => pki.with_reference(
                0,
                ekdys_peer::Reference::new(&pki.pin(1), SCOPE).unwrap(),
                &pki.other_root,
            ),
            "revoked-intermediate" => {
                let mut crls = pki.issue_crl("root", Some("intermediate.pem"), false);
                crls.extend(pki.issue_crl("intermediate", None, false));
                ekdys_peer::Pairing::new(
                    ekdys_peer::Reference::new(&pki.pin(1), SCOPE).unwrap(),
                    &pki.root,
                    pki.chain(0),
                    pki.key(0),
                    ekdys_peer::Revocations::new(
                        &crate::test_support::peer_pki::hash(&crls),
                        &crls,
                    )
                    .unwrap(),
                )
                .unwrap()
            }
            _ => pki.pair(
                0,
                if bad == "server-pin" { 2 } else { 1 },
                if bad == "scope" {
                    "dev.ekdys.account-status"
                } else {
                    SCOPE
                },
            ),
        };
        let asked = std::cell::Cell::new(false);
        std::thread::scope(|threads| {
            let serving = threads.spawn(|| {
                let stopped = || false;
                let network = Control::new(Instant::now(), &stopped);
                owner.serve_device_session(&listener, server, &selected, &network, &control)
            });
            let result = client.converse(
                listener.local_addr().unwrap(),
                if bad == "name" {
                    "wrong.ekdys.test"
                } else {
                    "peer.ekdys.test"
                },
                &network,
                |conversation| {
                    protocol::login(
                        conversation,
                        &selected,
                        |message| {
                            asked.set(true);
                            Ok(sign(&pair, message))
                        },
                        |session| session.logout(),
                    )
                },
            );
            assert!(result.is_err(), "client {bad}");
            assert!(serving.join().unwrap().is_err(), "server {bad}");
        });
        assert!(
            !asked.get(),
            "no application proof before exact TLS admission: {bad}"
        );
    }
    legal(&mut owner, &selected, &pair, &pki, &control);
}
