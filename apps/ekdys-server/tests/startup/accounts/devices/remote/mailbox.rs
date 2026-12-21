//! The deployed process keeps its selected owners across admitted clients.
use super::*;
use crate::accounts::mail_configuration;
use ekdys_peer::{
    Control, PasswordClient, Revocations,
    account::{email, live, password, registration},
};
use ekdys_server::accounts::mail::configuration::{ConfiguredMailer, MailConfigurationKey};

#[test]
#[ignore = "additional actual mailbox process journey after the original native plan"]
fn persistent_mailbox_process_refuses_two_clients_then_exits_cleanly_at_idle_deadline() {
    mailbox_process(Mode::Mail);
}

#[test]
#[ignore = "actual combined account listeners with independent user and mail authorities"]
fn registration_and_login_share_one_directory_and_stop_together() {
    mailbox_process(Mode::Combined);
}

#[test]
#[ignore = "actual combined account listeners with independent user and mail authorities"]
fn lost_registration_authority_stops_an_idle_login_connection() {
    mailbox_process(Mode::AuthorityLoss);
}

#[test]
fn deployed_registration_server_lists_devices_on_three_simultaneous_logins() {
    mailbox_process(Mode::Devices);
}

#[test]
fn login_listener_accepts_more_than_sixty_four_connections_then_still_authenticates() {
    mailbox_process(Mode::Churn);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Mail,
    Combined,
    Devices,
    Churn,
    AuthorityLoss,
}

fn mailbox_process(mode: Mode) {
    let with_login = mode != Mode::Mail;
    let pki = pki::Pki::new();
    let users = Directory::new();
    let selected = fixture(&users);
    let expected_users = current::expected(&users, &selected);
    let original_users = fs::read(users.path()).unwrap();
    let admin = Directory::new();
    let (initialized, delivery) = invoke(&admin, &"a".repeat(64), None, &[13; 32], false);
    assert!(initialized.status.success(), "{initialized:?}");
    let administrator: serde_json::Value = serde_json::from_slice(&delivery).unwrap();
    let mail = Directory::new();
    fs::write(mail.0.join("roots.pem"), &pki.root).unwrap();
    let (configured, hash) = mail_configuration::configure(
        &admin,
        &administrator,
        &mail,
        "new",
        administrator["password"].as_str().unwrap(),
        mail_configuration::PAYLOAD,
        true,
    );
    assert!(configured.status.success(), "{configured:?}");
    let cancelled = AtomicBool::new(false);
    let control = MailControl::new(Instant::now() + Duration::from_secs(15), &cancelled);
    let owner = ConfiguredMailer::open(
        &mail.path(),
        &"a".repeat(64),
        &hash,
        MailConfigurationKey::new(Zeroizing::new([21; 32])).unwrap(),
        &pki.root,
        &|| Ok(()),
    )
    .unwrap();
    let expected_mail = owner.current_selection(&control).unwrap();
    drop(owner);
    let original_mail = fs::read(mail.path()).unwrap();
    let approvals = Directory::new();
    ekdys_server::accounts::registration::RegistrationApprovals::initialize(
        &approvals.path(),
        &"a".repeat(64),
        Zeroizing::new([31; 32]),
    )
    .unwrap();
    let (stream, input) = crate::supervision::private_channel();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ekdys-server"));
    command
        .arg(if with_login {
            "--serve-registration"
        } else {
            "--serve-user-email"
        })
        .arg(users.path())
        .arg("a".repeat(64))
        .arg(selected["recordHash"].as_str().unwrap())
        .arg(mail.path())
        .arg(&hash)
        .arg(mail.0.join("roots.pem"))
        .arg(approvals.path())
        .args(if mode == Mode::Churn {
            &["2", "20", "--login", "--connection-limits", "4", "128"][..]
        } else if with_login {
            &["2", "20", "--login"][..]
        } else {
            &["3", "10"][..]
        })
        .stdin(Stdio::from(OwnedFd::from(input)));
    let child = ChildOwner::spawn(command, OutputMode::Capture, OutputMode::Capture).unwrap();
    let mut stream = BufReader::new(stream);
    stream.get_mut().write_all(&[7; 32]).unwrap();
    // All logins recheck the same authority during each operation.
    let authority_requests = match mode {
        Mode::Devices => 3 * ekdys_peer::Service::MAX_ACCEPTED,
        Mode::Churn => 4 * 65 + ekdys_peer::Service::MAX_ACCEPTED,
        _ => ekdys_peer::Service::MAX_ACCEPTED,
    };
    let mut users_current = current::activate_with_budget(
        &mut stream,
        &selected,
        expected_users,
        &pki,
        false,
        authority_requests,
    );
    assert_eq!(
        line(&mut stream)["state"],
        "registration-approval-key-required"
    );
    stream.get_mut().write_all(&[31; 32]).unwrap();
    stream.get_mut().write_all(&[21; 32]).unwrap();
    let mail_current = current::activate(
        &mut stream,
        &serde_json::json!({"recordHash":hash}),
        expected_mail,
        &pki,
        false,
    );
    let channel = stream.get_mut();
    channel.write_all(&[127, 0, 0, 1, 0, 0]).unwrap();
    if with_login {
        channel.write_all(&[127, 0, 0, 1]).unwrap();
        let key = pki.key(1);
        for part in [pki.chain(1), &*key] {
            channel
                .write_all(&(part.len() as u32).to_be_bytes())
                .unwrap();
        }
        channel.write_all(pki.chain(1)).unwrap();
        channel.write_all(&key).unwrap();
        channel.write_all(&[127, 0, 0, 1, 0, 0]).unwrap();
    } else {
        channel.write_all(&decode_hex(&pki.pin(0))).unwrap();
        channel.write_all(&[127, 0, 0, 1]).unwrap();
        pairing(channel, &pki, 1);
        channel.write_all(&[1, 127, 0, 0, 1]).unwrap();
        channel.write_all(&decode_hex(&pki.pin(2))).unwrap();
    }
    let ready = line(&mut stream);
    assert_eq!(ready["state"], "ready");
    let address = ready["address"].as_str().unwrap().parse().unwrap();
    if mode == Mode::AuthorityLoss {
        let client = registration_client(&pki);
        let result = with_login_session(&pki, &ready, &selected, |session| {
            session.whoami()?;
            users_current.stop();
            let control = Control::new(Instant::now(), &|| false);
            assert!(registration_exchange(&client, address, b"{}", &control).is_err());
            let (output, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
            assert!(!timed_out && !output.status.success(), "{output:?}");
            assert!(output.stdout.is_empty());
            assert_eq!(output.stderr, b"current_unavailable\n");
            Err("synthetic_session_abandoned")
        });
        assert_eq!(result, Err("synthetic_session_abandoned"));
    } else if with_login {
        let probes = if mode == Mode::Churn {
            successive_probes(&pki, &ready)
        } else {
            Ok(())
        };
        if let Err(code) =
            probes.and_then(|()| while_logged_in(&pki, &ready, &selected, mode == Mode::Devices))
        {
            stream
                .get_mut()
                .shutdown(std::net::Shutdown::Write)
                .unwrap();
            let (output, timed_out) = child.finish(Duration::from_secs(5)).unwrap();
            panic!(
                "combined listeners: {code}, timeout={timed_out}, server={:?}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        // Supervisor EOF also wakes the idle login listener.
        stream
            .get_ref()
            .shutdown(std::net::Shutdown::Write)
            .unwrap();
        finish(child, Duration::from_secs(5));
    } else {
        for (workflow, client) in [0, 2].into_iter().enumerate() {
            // Syntactically invalid input is rejected before any SMTP operation.
            // This verifies deployment admission/continuation; complete mailbox
            // proofs use the existing library journey with a synthetic mail owner.
            assert!(
                pki.pair(client, 1, email::SCOPE)
                    .connect(
                        address,
                        "peer.ekdys.test",
                        b"{}",
                        &Control::new(Instant::now(), &|| false),
                    )
                    .is_err()
            );
            if stream.fill_buf().unwrap().is_empty() {
                panic!("mailbox exited after client {client}");
            }
            let refusal = line(&mut stream);
            assert_eq!(
                refusal,
                serde_json::json!({"state":"rejected", "workflow":workflow, "code":"peer_account_protocol"})
            );
        }
        finish(child, Duration::from_secs(15));
    }
    drop((stream, users_current, mail_current));
    assert_eq!(fs::read(users.path()).unwrap(), original_users);
    assert_eq!(fs::read(mail.path()).unwrap(), original_mail);
}

fn finish(child: ChildOwner, timeout: Duration) {
    let (output, timed_out) = child.finish(timeout).unwrap();
    assert!(!timed_out && output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}

fn registration_client(pki: &pki::Pki) -> PasswordClient {
    let revocations = Revocations::new(&pki::hash(&pki.crls), &pki.crls).unwrap();
    PasswordClient::registration(&pki.pin(1), &pki.root, revocations).unwrap()
}

fn registration_exchange(
    client: &PasswordClient,
    address: SocketAddrV4,
    body: &[u8],
    control: &Control<'_>,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut frame = Zeroizing::new(vec![7; email::REGISTRATION_PROOF_BYTES]);
    frame.extend_from_slice(body);
    client.converse(address, "peer.ekdys.test", control, |peer| {
        peer.send(&frame)?;
        peer.receive()
    })
}

fn successive_probes(pki: &pki::Pki, ready: &serde_json::Value) -> Result<(), &'static str> {
    let revocations = Revocations::new(&pki::hash(&pki.crls), &pki.crls)?;
    let client = PasswordClient::new(&pki.pin(1), &pki.root, revocations, true)?;
    let instance = decode_hex(ready["instance"].as_str().unwrap())
        .try_into()
        .unwrap();
    let address = ready["loginAddress"].as_str().unwrap().parse().unwrap();
    for _ in 0..65 {
        let lifetime = live::Lifetime::new(Instant::now());
        let network = Control::for_live(&lifetime, &|| false);
        client.converse(address, "peer.ekdys.test", &network, |wire| {
            password::probe(wire, &instance, &[0xaa; 32])
        })?;
    }
    Ok(())
}

fn with_login_session(
    pki: &pki::Pki,
    ready: &serde_json::Value,
    selected: &serde_json::Value,
    operation: impl FnOnce(
        &mut ekdys_peer::account::session::AccountSession<'_, '_, '_>,
    ) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let revocations = Revocations::new(&pki::hash(&pki.crls), &pki.crls).unwrap();
    let client = PasswordClient::new(&pki.pin(1), &pki.root, revocations, true).unwrap();
    let id = password::UserSelection::new(
        ready["instance"].as_str().unwrap(),
        &"a".repeat(64),
        selected["id"].as_str().unwrap(),
    )
    .unwrap();
    let credential = password::Credential::Password(Zeroizing::new(
        selected["password"].as_str().unwrap().into(),
    ));
    let address = ready["loginAddress"].as_str().unwrap().parse().unwrap();
    let lifetime = live::Lifetime::new(Instant::now());
    let network = Control::for_live(&lifetime, &|| false);
    client.converse(address, "peer.ekdys.test", &network, |conversation| {
        password::login_public(conversation, &id, credential, operation)
    })
}

fn while_logged_in(
    pki: &pki::Pki,
    ready: &serde_json::Value,
    selected: &serde_json::Value,
    second_device: bool,
) -> Result<(), &'static str> {
    let deployment = "a".repeat(64);
    let instance = ready["instance"].as_str().unwrap();
    let address = ready["address"].as_str().unwrap().parse().unwrap();
    assert_ne!(
        address,
        ready["loginAddress"]
            .as_str()
            .unwrap()
            .parse::<SocketAddrV4>()
            .unwrap()
    );
    let registration = registration_client(pki);
    with_login_session(pki, ready, selected, |session| {
        session.whoami()?;
        if second_device {
            use ekdys_peer::account::presence::Platform;
            assert!(session.device_presence(Some(Platform::Macos))?.visible);
            with_login_session(pki, ready, selected, |phone| {
                let peers = phone.device_presence(None)?.devices;
                assert_eq!(peers.len(), 1);
                assert_eq!(peers[0].platform, Platform::Macos);
                // Two established clients must not monopolize the accept path.
                with_login_session(pki, ready, selected, |third| {
                    third.whoami()?;
                    session.whoami()?;
                    phone.whoami()?;
                    third.logout()
                })?;
                phone.whoami()?;
                phone.logout()
            })?;
        }
        for operation in [
            email::Operation::Register,
            email::Operation::RegistrationStatus,
        ] {
            let request = email::Request {
                version: 1,
                operation,
                instance,
                deployment: &deployment,
                email: "pending@example.test",
                user: None,
                password: None,
                platform: None,
            };
            let receipt = email::execute_with(
                &request,
                Instant::now() + Duration::from_secs(5),
                &|| Ok(()),
                |_| panic!("pending approval cannot send mail"),
                |_| panic!("pending approval cannot prepare an account"),
                &email::Confirmation::default(),
                |body, control| registration_exchange(&registration, address, body, control),
            )?;
            assert!(matches!(
                receipt,
                email::Receipt::Registration(registration::Status::PendingApproval)
            ));
        }
        // The registration quota is exhausted, yet the original login still works.
        session.whoami()?;
        session.logout()
    })
}
