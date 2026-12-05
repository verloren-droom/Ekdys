//! Real listener assembly using disposable approvals and mail configuration.
use super::*;

pub(in super::super) struct RegistrationFixture {
    settings: crate::accounts::Directory,
    approvals: crate::accounts::Directory,
    state: crate::accounts::Directory,
    hash: String,
    selection: Selection,
    keys: Zeroizing<[u8; 64]>,
}

impl RegistrationFixture {
    pub(in super::super) fn new(pki: &pki::Pki) -> Self {
        Self::configured(pki, "sender@example.test", None)
    }

    pub(in super::super) fn configured(
        pki: &pki::Pki,
        mailbox: &str,
        selected: Option<(&Path, &Path)>,
    ) -> Self {
        use crate::accounts::{Directory, mail_configuration};
        use ekdys_server::accounts::{
            mail::{
                MailControl,
                configuration::{ConfiguredMailer, MailConfigurationKey},
            },
            registration::RegistrationApprovals,
        };
        let deployment = "a".repeat(64);
        let settings = Directory::new();
        let approvals = Directory::new();
        let state = Directory::new();
        let admin = Directory::new();
        let admin_key = random_root();
        let approvals_key = random_root();
        let mail_key = random_root();
        let secret = initialize_administrator(&admin, &admin_key);
        let identity: Value = serde_json::from_slice(&secret).unwrap();
        let (endpoint, roots) = match selected {
            Some((endpoint, roots)) => (
                ekdys_core::parse_json(&fs::read_to_string(endpoint).unwrap()).unwrap(),
                fs::read(roots).unwrap(),
            ),
            None => (
                json!({"version":1,"host":"smtp.invalid","address":"8.8.8.8","port":465}),
                pki.root.to_vec(),
            ),
        };
        fs::write(settings.path().with_file_name("roots.pem"), &roots).unwrap();
        let endpoint =
            serde_json::to_vec(&json!({"smtp":endpoint,"mailbox":mailbox,"authorization":""}))
                .unwrap();
        let (output, hash) = mail_configuration::configure_with_keys(
            &admin,
            &identity,
            &settings,
            "new",
            (
                identity["password"].as_str().unwrap(),
                &admin_key,
                &mail_key,
            ),
            &endpoint,
            true,
        );
        assert!(output.status.success(), "{output:?}");
        RegistrationApprovals::initialize(&approvals.path(), &deployment, approvals_key.clone())
            .unwrap();
        let mut keys = Zeroizing::new([0; 64]);
        keys[..32].copy_from_slice(&*approvals_key);
        keys[32..].copy_from_slice(&*mail_key);
        let owner = ConfiguredMailer::open(
            &settings.path(),
            &deployment,
            &hash,
            MailConfigurationKey::new(mail_key).unwrap(),
            &roots,
            &|| Ok(()),
        )
        .unwrap();
        let cancelled = AtomicBool::new(false);
        let control = MailControl::new(Instant::now() + Duration::from_secs(5), &cancelled);
        Self {
            settings,
            approvals,
            state,
            hash,
            selection: owner.current_selection(&control).unwrap(),
            keys,
        }
    }

    pub(in super::super) fn arguments(&self) -> [String; 5] {
        [
            "--registration".into(),
            self.settings.path().to_str().unwrap().into(),
            self.hash.clone(),
            self.settings
                .path()
                .with_file_name("roots.pem")
                .to_str()
                .unwrap()
                .into(),
            self.approvals.path().to_str().unwrap().into(),
        ]
    }

    pub(in super::super) fn keys(&self) -> &[u8; 64] {
        &self.keys
    }

    pub(in super::super) fn approvals_key(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(
            self.keys[..32]
                .try_into()
                .expect("fixed approval key length"),
        )
    }

    pub(in super::super) fn approvals_path(&self) -> PathBuf {
        self.approvals.path()
    }

    pub(in super::super) fn authority(&self, offer: &Value, pki: &pki::Pki) -> Current {
        self.activate(offer, pki, Instant::now() + Duration::from_secs(60), None)
    }

    pub(in super::super) fn activate(
        &self,
        offer: &Value,
        pki: &pki::Pki,
        deadline: Instant,
        previous: Option<Current>,
    ) -> Current {
        assert_eq!(offer["owner"], "mail");
        assert_eq!(offer["recordHash"], self.hash);
        let previous = previous.map(|mut current| current.finish());
        let selected = previous
            .as_ref()
            .map_or(self.selection, |owner| owner.state().unwrap().selection);
        assert_eq!(offer["currentRevision"], selected.revision);
        assert_eq!(offer["currentHash"], hex(&selected.hash));
        let next = Selection {
            instance: decode(offer["instance"].as_str().unwrap())
                .try_into()
                .unwrap(),
            ..selected
        };
        let owner = if let Some(mut owner) = previous {
            owner
                .activate(owner.state().unwrap().generation, next, &|| Ok(()))
                .unwrap();
            owner
        } else {
            Authority::initialize(&self.state.path(), next, random_root(), &|| Ok(())).unwrap()
        };
        Current::serve_until(owner, pki, deadline)
    }
}

pub(in super::super) fn pending_registration(
    pki: &pki::Pki,
    address: SocketAddrV4,
    instance: &str,
) {
    use ekdys_peer::account::{email::Operation, registration::Status};
    for operation in [Operation::Register, Operation::RegistrationStatus] {
        assert_registration_status(pki, address, instance, operation, Status::PendingApproval);
    }
}

pub(in super::super) fn assert_registration_status(
    pki: &pki::Pki,
    address: SocketAddrV4,
    instance: &str,
    operation: ekdys_peer::account::email::Operation,
    status: ekdys_peer::account::registration::Status,
) {
    use ekdys_peer::{PasswordClient, Revocations, account::email};
    let roots = Revocations::new(&pki::hash(&pki.crls), &pki.crls).unwrap();
    let client = PasswordClient::registration(&pki.pin(1), &pki.root, roots).unwrap();
    let request = email::Request {
        version: 1,
        operation,
        instance,
        deployment: &"a".repeat(64),
        email: "chat-pending@example.test",
        user: None,
        password: None,
        platform: None,
    };
    let receipt = email::execute_with(
        &request,
        Instant::now() + Duration::from_secs(5),
        &|| Ok(()),
        |_| panic!("approval must precede SMTP"),
        |_| panic!("unexpected activation"),
        &email::Confirmation::default(),
        |body, control| {
            let mut frame = Zeroizing::new(vec![9; email::REGISTRATION_PROOF_BYTES]);
            frame.extend_from_slice(body);
            client.converse(address, "peer.ekdys.test", control, |peer| {
                peer.send(&frame)?;
                peer.receive()
            })
        },
    )
    .unwrap();
    assert!(matches!(receipt, email::Receipt::Registration(received) if received == status));
}
