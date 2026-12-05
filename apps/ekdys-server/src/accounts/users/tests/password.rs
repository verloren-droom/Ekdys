use super::*;
use crate::test_support::peer_pki as pki;
use ekdys_peer::{
    Control, Listener,
    account::password::{self, UserSelection},
};

fn exchange(
    owner: &mut UserDirectory,
    selected: &UserSelection,
    requested: &UserSelection,
    secret: &str,
    control: &MailControl<'_>,
) -> (Result<(), &'static str>, Result<(), &'static str>) {
    let pki = pki::Pki::new();
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::scope(|threads| {
        let serving = threads.spawn(|| {
            let stopped = || false;
            let network = Control::new(Instant::now(), &stopped);
            owner.serve_password_session(
                &listener,
                pki.pair(1, 0, password::SCOPE),
                selected,
                &network,
                control,
            )
        });
        let client = pki.pair(0, 1, password::SCOPE).converse(
            address,
            "peer.ekdys.test",
            &network,
            |conversation| {
                password::login(
                    conversation,
                    requested,
                    Zeroizing::new(secret.into()),
                    |session| {
                        session.whoami()?;
                        session.logout()?;
                        assert_eq!(session.whoami(), Err("peer_account_session_closed"));
                        Ok(())
                    },
                )
            },
        );
        (serving.join().unwrap(), client)
    })
}

#[test]
fn password_network_login_rejects_wrong_selection_password_and_old_credentials_then_recovers() {
    let directory = Directory::new();
    let cancel = AtomicBool::new(false);
    let control = control(&cancel);
    let mut owner = directory.init(&control);
    let (id, password) = activate(
        &mut owner,
        &mut Mail::new(),
        "remote-password@example.test",
        &control,
    );
    let selected = owner.select_user(&id, &control).unwrap();
    let original = fs::read(directory.path()).unwrap();
    let mut wrong = selected.clone();
    wrong.instance = [3; 32];
    let (server, client) = exchange(&mut owner, &selected, &wrong, &password, &control);
    assert_eq!(server, Err("account_unauthorized"));
    assert!(client.is_err());
    let (server, client) = exchange(&mut owner, &selected, &selected, &"0".repeat(64), &control);
    assert_eq!(server, Err("account_unauthorized"));
    assert!(client.is_err());
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    assert_eq!(
        exchange(&mut owner, &selected, &selected, &password, &control),
        (Ok(()), Ok(()))
    );
    let mut session = owner
        .login(&id, &password, Instant::now(), &control)
        .unwrap();
    let prepared = owner
        .prepare_password_rotation(&mut session, &password, &control)
        .unwrap();
    let hash = prepared.candidate().record_hash().to_owned();
    let mut encoded = Zeroizing::new(Vec::new());
    prepared.commit(&hash, &mut *encoded).unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(
        exchange(&mut owner, &selected, &selected, &password, &control).0,
        Err("account_unauthorized")
    );
    assert_eq!(
        exchange(
            &mut owner,
            &selected,
            &selected,
            receipt["password"].as_str().unwrap(),
            &control
        ),
        (Ok(()), Ok(()))
    );
    owner.close().unwrap();
    let mut owner = directory.open(&hash, &control);
    assert_eq!(
        owner.serve_password_session(
            &Listener::bind(
                "127.0.0.1:0".parse().unwrap(),
                &Control::new(Instant::now(), &|| false)
            )
            .unwrap(),
            pki::Pki::new().pair(1, 0, password::SCOPE),
            &selected,
            &Control::new(Instant::now(), &|| false),
            &control
        ),
        Err("account_unauthorized")
    );
    let current = owner.select_user(&id, &control).unwrap();
    assert_ne!(current.instance, selected.instance);
    assert_eq!(
        exchange(
            &mut owner,
            &current,
            &current,
            receipt["password"].as_str().unwrap(),
            &control
        ),
        (Ok(()), Ok(()))
    );
    owner.close().unwrap();
}

#[test]
fn password_challenge_binds_exact_identity_connection_and_purpose_before_secret_release() {
    let selection = UserSelection::new(
        &"1".repeat(64),
        &"2".repeat(64),
        &format!("user:{}", "3".repeat(32)),
    )
    .unwrap();
    let binding = [4; 32];
    let challenge = password::challenge(&selection, &binding).unwrap();
    assert_eq!(
        password::check_challenge(&challenge, &selection, &binding),
        Ok(())
    );
    for offset in [0, 32, 64, challenge.len() - 1] {
        let mut changed = challenge.clone();
        changed[offset] ^= 1;
        assert_eq!(
            password::check_challenge(&changed, &selection, &binding),
            Err("peer_account_protocol")
        );
    }
    assert_eq!(
        password::check_challenge(&challenge, &selection, &[5; 32]),
        Err("peer_account_protocol")
    );
    assert_eq!(
        UserSelection::parse(&challenge).err(),
        Some("peer_account_protocol")
    );
    assert_eq!(
        UserSelection::parse(&[0; 80]).err(),
        Some("peer_account_protocol")
    );
}

#[test]
fn wrong_tls_bound_password_challenge_never_receives_the_client_secret() {
    let pki = pki::Pki::new();
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    let selection = UserSelection::new(
        &"1".repeat(64),
        &"2".repeat(64),
        &format!("user:{}", "3".repeat(32)),
    )
    .unwrap();
    std::thread::scope(|threads| {
        let serving = threads.spawn(|| {
            let stopped = || false;
            let network = Control::new(Instant::now(), &stopped);
            listener.converse(pki.pair(1, 0, password::SCOPE), &network, |conversation| {
                assert_eq!(*conversation.receive()?, selection.to_bytes()?);
                let mut message =
                    password::challenge(&selection, &conversation.account_binding()?)?;
                *message.last_mut().unwrap() ^= 1;
                conversation.send(&message)?;
                assert!(
                    conversation.receive().is_err(),
                    "no password frame after a rejected challenge"
                );
                Err::<(), _>("synthetic_password_challenge_rejected")
            })
        });
        let client = pki.pair(0, 1, password::SCOPE).converse(
            address,
            "peer.ekdys.test",
            &network,
            |conversation| {
                password::login(
                    conversation,
                    &selection,
                    Zeroizing::new("7".repeat(64)),
                    |_| -> Result<(), &'static str> {
                        panic!("bad server identity cannot create an account session")
                    },
                )
            },
        );
        assert_eq!(client, Err("peer_account_protocol"));
        assert_eq!(
            serving.join().unwrap(),
            Err("synthetic_password_challenge_rejected")
        );
    });
}
