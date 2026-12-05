use super::*;
use ekdys_peer::{
    Control as Network,
    account::{
        management,
        password::{Credential, LoginName, UserSelection},
    },
};

pub struct AdministratorLogin<'a> {
    pub access: ServerAccess<'a>,
    pub selected: &'a UserSelection,
    pub password: Zeroizing<String>,
}
enum Transport<'a> {
    Mutual(ekdys_peer::Pairing),
    Password(&'a ekdys_peer::PasswordClient),
}

pub struct ManagementClient<'a, 'user> {
    transport: ekdys_peer::PasswordClient,
    address: std::net::SocketAddrV4,
    name: &'a str,
    login: &'a LoginName<'user>,
}

impl ServerProfile {
    pub fn manage_public(
        &self,
        login: &LoginName<'_>,
        credential: Credential,
        action: management::Action,
        control: &Control<'_>,
        confirm: impl FnOnce(&[u8; 32]) -> Result<[u8; 32], &'static str>,
        finished: impl FnOnce(
            Zeroizing<Vec<u8>>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.prepare_management(login)?
            .request(credential, action, control, confirm, finished)
    }

    pub fn prepare_management<'a, 'user>(
        &'a self,
        login: &'a LoginName<'user>,
    ) -> Result<ManagementClient<'a, 'user>, &'static str> {
        let (authority, deployment) = self.password_selection()?.ok_or("server_profile_invalid")?;
        let selected = login.selection();
        if !self.administrator_profile()
            || parse_hex::<32>(authority) != Some(selected.instance)
            || parse_hex::<32>(deployment) != Some(selected.deployment)
        {
            return Err("server_profile_invalid");
        }
        let (name, port) = self.endpoint()?;
        Ok(ManagementClient {
            transport: self.management_password_client()?,
            address: std::net::SocketAddrV4::new(self.address()?, port),
            name,
            login,
        })
    }
}

impl ManagementClient<'_, '_> {
    /// The scoped verifier is reused. Every request still opens and authenticates its own TLS connection.
    pub fn request(
        &self,
        credential: Credential,
        action: management::Action,
        control: &Control<'_>,
        confirm: impl FnOnce(&[u8; 32]) -> Result<[u8; 32], &'static str>,
        finished: impl FnOnce(
            Zeroizing<Vec<u8>>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        exchange(
            (
                Transport::Password(&self.transport),
                self.address,
                self.name,
            ),
            (self.login, credential, action),
            (control, &|| control.check()),
            confirm,
            finished,
        )
    }
}

impl Registry {
    pub fn manage_server(
        &self,
        login: AdministratorLogin<'_>,
        action: management::Action,
        control: &Control<'_>,
        confirm: impl FnOnce(&[u8; 32]) -> Result<[u8; 32], &'static str>,
        finished: impl FnOnce(
            Zeroizing<Vec<u8>>,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let AdministratorLogin {
            access,
            selected,
            password,
        } = login;
        let active = self.0.as_ref().ok_or("server_registry_retired")?;
        active.current(control)?;
        let server = active.configuration.server(access.server)?;
        let (pairing, address, name) =
            server.account_pairing(access.chain, access.key, management::SCOPE)?;
        let current = || active.current(control);
        exchange(
            (Transport::Mutual(pairing), address, name),
            (
                &LoginName::Subject(selected.clone()),
                Credential::Password(password),
                action,
            ),
            (control, &current),
            confirm,
            finished,
        )
    }
}

fn exchange(
    (transport, address, name): (Transport<'_>, std::net::SocketAddrV4, &str),
    (selected, credential, action): (&LoginName<'_>, Credential, management::Action),
    (control, current): (&Control<'_>, &dyn Fn() -> Result<(), &'static str>),
    confirm: impl FnOnce(&[u8; 32]) -> Result<[u8; 32], &'static str>,
    finished: impl FnOnce(
        Zeroizing<Vec<u8>>,
        &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let request = management::Request::new(action)?;
    let confirmation = management::Confirmation::default();
    let network = Network::new(Instant::now(), control.cancelled)
        .with_deadline(control.deadline())
        .with_traffic(control.traffic)
        .with_limit(ekdys_peer::account::plugins::MAX_ATTACHMENT_FRAME_BYTES);
    let network = network.with_release(current);
    let result = (|| {
        let operation = |conversation: &mut ekdys_peer::Conversation<'_, '_>| {
            management::execute_public(
                conversation,
                selected,
                credential,
                &request,
                confirm,
                &confirmation,
            )
        };
        let receipt = match transport {
            Transport::Mutual(pairing) => pairing.converse(address, name, &network, operation),
            Transport::Password(client) => client.converse(address, name, &network, operation),
        }?;
        current()?;
        finished(receipt, current).and_then(|()| current())
    })();
    confirmation.result(result)
}
