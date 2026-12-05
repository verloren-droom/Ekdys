//! Two synthetic chat identities and one independently held activation for the managed application.
use super::*;
use ekdys_server::accounts::{
    mail::MailControl,
    users::{UserDirectory, UserDirectoryKey},
};

pub(super) const MAILBOXES: [&str; 2] = ["chat-alice@example.test", "chat-bob@example.test"];

pub(super) struct ChatAccounts {
    directory: crate::accounts::Directory,
    state: crate::accounts::Directory,
    initial: Selection,
    checker: Option<Current>,
    package: ekdys_package::Package,
    path: PathBuf,
    additional_source: Option<Ipv4Addr>,
    accounts: [Value; 2],
    directory_revision: u64,
    directory_hash: String,
    profile: Value,
}

impl ChatAccounts {
    pub(super) fn new(path: PathBuf, additional_source: Option<Ipv4Addr>) -> Self {
        let directory = crate::accounts::Directory::new();
        let first = crate::accounts::devices::fixture_with_mailbox(&directory, MAILBOXES[0]);
        let stopped = AtomicBool::new(false);
        let control = MailControl::new(Instant::now() + Duration::from_secs(15), &stopped);
        let mut owner = UserDirectory::open(
            &directory.path(),
            &"a".repeat(64),
            first["recordHash"].as_str().unwrap(),
            UserDirectoryKey::new(Zeroizing::new([7; 32])).unwrap(),
            &control,
        )
        .unwrap();
        let second = crate::accounts::devices::activate_fixture(&mut owner, MAILBOXES[1], &control);
        let initial = owner.current_selection(&control).unwrap();
        owner.close().unwrap();
        let package = ekdys_package::Package::read(&path).unwrap();
        Self {
            directory,
            state: crate::accounts::Directory::new(),
            initial,
            checker: None,
            package,
            path,
            additional_source,
            directory_revision: second["revision"].as_u64().unwrap(),
            directory_hash: second["recordHash"].as_str().unwrap().to_owned(),
            accounts: [first, second],
            profile: Value::Null,
        }
    }

    pub(super) fn users(&self) -> Vec<&str> {
        self.accounts
            .iter()
            .map(|a| a["id"].as_str().unwrap())
            .collect()
    }

    pub(super) fn client_digest(&self) -> String {
        hex(self.package.sha256())
    }

    pub(super) fn prefix(&self, announcements: &Path) -> Vec<String> {
        let mut arguments = vec![
            "--plugin-account".into(),
            self.directory.path().to_str().unwrap().into(),
            "a".repeat(64),
            self.directory_hash.clone(),
            self.client_digest(),
            "chat".into(),
            "--announcements".into(),
            announcements.to_str().unwrap().into(),
        ];
        if let Some(source) = self.additional_source {
            arguments.extend(["--additional-source".into(), source.to_string()]);
        }
        arguments.push("--publish-services".into());
        arguments
    }

    pub(super) fn activate(
        &mut self,
        channel: &mut BufReader<UnixStream>,
        pki: &pki::Pki,
        local: Ipv4Addr,
        announcement_key: &[u8; 32],
        expires: Instant,
    ) {
        frame(channel.get_mut(), &[7; 32]);
        let offer = line(channel);
        assert_eq!(offer["owner"], "plugin-account");
        assert_eq!(
            offer["recordHash"], self.directory_hash,
            "account-selection-changed"
        );
        let instance = decode(offer["instance"].as_str().unwrap())
            .try_into()
            .unwrap();
        let previous = self.checker.take().map(|mut serving| serving.finish());
        let expected = previous
            .as_ref()
            .map_or(self.initial, |owner| owner.state().unwrap().selection);
        assert_eq!(offer["currentRevision"], expected.revision);
        assert_eq!(offer["currentHash"], hex(&expected.hash));
        let selection = Selection {
            instance,
            ..expected
        };
        let owner = if let Some(mut owner) = previous {
            owner
                .activate(owner.state().unwrap().generation, selection, &|| Ok(()))
                .unwrap();
            owner
        } else {
            Authority::initialize(&self.state.path(), selection, random_root(), &|| Ok(())).unwrap()
        };
        let serving = Current::serve_until(owner, pki, expires);
        let mut material = Zeroizing::new(serving.material.to_vec());
        material.extend_from_slice(announcement_key);
        material.push(1);
        material.extend(ekdys_peer::account::plugins::open_payload(
            self.package.sha256(),
            false,
        ));
        material.extend(local.octets());
        material.extend([0, 0]);
        material.extend(local.octets());
        let key = pki.key(1);
        for field in [pki.chain(1), &*key] {
            material.extend((field.len() as u32).to_be_bytes());
        }
        material.extend(pki.chain(1));
        material.extend(&*key);
        frame(channel.get_mut(), &material);
        self.checker = Some(serving);
        self.profile = json!({"id":"chat","address":local.to_string(), "certificate":pki.pin(1),
            "crl_sha256":pki::hash(&pki.crls),"roots":std::str::from_utf8(&pki.root).unwrap(),
            "crls":std::str::from_utf8(&pki.crls).unwrap(), "account_authority":hex(&instance),"account_deployment":"a".repeat(64)});
    }

    pub(super) fn ready(&mut self, channel: &mut BufReader<UnixStream>, parent: &Path) {
        let ready = line(channel);
        assert_eq!(ready["state"], "account-plugins-ready");
        assert_eq!(ready["instance"], self.profile["account_authority"]);
        let address: SocketAddrV4 = ready["address"].as_str().unwrap().parse().unwrap();
        assert_eq!(address.ip().to_string(), self.profile["address"]);
        self.profile["origin"] = format!("https://peer.ekdys.test:{}", address.port()).into();
        if let Some(registration) = ready["registrationAddress"].as_str() {
            let registration: SocketAddrV4 = registration.parse().unwrap();
            assert_eq!(registration.ip(), address.ip());
            self.profile["registration_port"] = registration.port().to_string().into();
            self.profile["registration_authority"] = self.profile["account_authority"].clone();
        }
        let next = parent.join("chat-login.new");
        write_public(&next, &self.profile);
        fs::rename(next, parent.join("chat-login.json")).unwrap();
    }

    pub(super) fn account_stopped(&mut self, receipt: &Value) {
        assert_eq!(receipt["instance"], self.profile["account_authority"]);
        let revision = receipt["revision"].as_u64().unwrap();
        let hash = receipt["recordHash"].as_str().unwrap();
        assert!(ekdys_core::encoding::parse_hex::<32>(hash).is_some_and(|hash| hash != [0; 32]));
        assert!(
            revision > self.directory_revision
                || revision == self.directory_revision && hash == self.directory_hash
        );
        self.directory_revision = revision;
        self.directory_hash = hash.to_owned();
    }

    pub(super) fn credentials(&self, index: usize, peer: &mut UnixStream) {
        let account = &self.accounts[index];
        let mailbox = MAILBOXES[index];
        let encoded = Zeroizing::new(
            serde_json::to_vec(
                &json!({"id":account["id"],"mailbox":mailbox,"password":account["password"]}),
            )
            .unwrap(),
        );
        let _ = peer.write_all(&encoded);
    }

    pub(super) fn prepare_conversation(
        &self,
        cli: &Path,
        admin_profile: &str,
        binding: &str,
        admin: (&str, &str),
    ) {
        let config = self.state.path().with_file_name("client");
        fs::DirBuilder::new().mode(0o700).create(&config).unwrap();
        let digest = hex(self.package.sha256());
        let library = config.join("installed");
        super::super::chat::account::install_client_plugin(cli, &library, &self.path, &digest);
        let probe = selected_path("EKDYS_TEST_ACCOUNT_GUI_PROBE");
        let other_digest = super::super::chat::account::install_other_chat_package(
            cli, &config, &library, &self.path,
        );
        let raw = self.profile.to_string();
        let checked = client::check_public_profile(cli, &raw);
        let mut group = None;
        for (index, mode) in [
            (0, "friend-request"),
            (1, "friend-accept"),
            (0, "chat-overlap"),
            (0, "group-create"),
            (1, "group-join"),
        ] {
            let mut request = json!({"profile":raw,"connectionSha256":checked["connectionSha256"],
                "user":MAILBOXES[index],"password":self.accounts[index]["password"],"library":library,
                "pluginDigest":digest,"peer":self.accounts[1-index]["id"]});
            if mode == "chat-overlap" {
                request["peerPassword"] = self.accounts[1 - index]["password"].clone();
            }
            if mode == "group-join" {
                request["groupId"] = Value::String(group.take().unwrap());
            }
            group = super::super::chat::account::probe_workspace(&probe, cli, mode, request);
        }
        let mut admin_login = json!({"profile":admin_profile,"connectionSha256":binding,"user":admin.0,"password":admin.1,"library":library,"pluginDigest":digest,"peer":self.accounts[0]["id"],"otherDigest":other_digest});
        let ordinary = json!({"profile":raw,"connectionSha256":checked["connectionSha256"],"user":MAILBOXES[0],"password":self.accounts[0]["password"],"library":library,"pluginDigest":digest,"peer":admin.0,"peerNickname":"Administrator"});
        super::super::chat::account::probe_workspace(&probe, cli, "friend-request", {
            let mut request = admin_login.clone();
            request.as_object_mut().unwrap().remove("otherDigest");
            request
        });
        super::super::chat::account::probe_workspace(
            &probe,
            cli,
            "friend-accept",
            ordinary.clone(),
        );
        super::super::chat::account::probe_workspace(
            &probe,
            cli,
            "participant-send",
            admin_login.take(),
        );
        super::super::chat::account::probe_workspace(&probe, cli, "participant-receive", ordinary);
    }
}
