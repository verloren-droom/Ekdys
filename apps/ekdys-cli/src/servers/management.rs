use super::*;
use crate::server_profile::management::{Transport, exchange};
use ekdys_peer::account::{
    management,
    password::{Credential, LoginName, UserSelection},
};

pub struct AdministratorLogin<'a> {
    pub access: ServerAccess<'a>,
    pub selected: &'a UserSelection,
    pub password: Zeroizing<String>,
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
