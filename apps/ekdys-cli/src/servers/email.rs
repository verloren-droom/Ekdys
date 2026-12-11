//! Mailbox operations keep the selected server authoritative for the whole flow.
use super::*;
use crate::server_profile::email::exchange;
use ekdys_peer::{
    Reference,
    account::{Candidate, email},
};

impl Registry {
    pub fn email_account(
        &self,
        access: ServerAccess<'_>,
        request: &email::Request<'_>,
        control: &Control<'_>,
        code: impl FnMut(email::CodePrompt) -> Result<email::CodeAnswer, &'static str>,
        confirm: impl FnOnce(&Candidate) -> Result<[u8; 32], &'static str>,
        finished: impl FnOnce(
            email::Receipt,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        request.validate()?;
        let active = self.0.as_ref().ok_or("server_registry_retired")?;
        active.current(control)?;
        let server = active.configuration.server(access.server)?;
        let (pairing, address, name) =
            server.account_pairing(access.chain, access.key, email::SCOPE)?;
        let connector = pairing.connector(
            Reference::new(&encode_hex(pairing.peer_sha256()), email::SCOPE)?,
            address,
            name,
        )?;
        let current = || active.current(control);
        exchange(
            (request, control, &current),
            code,
            confirm,
            finished,
            |body, control| connector.query(body, control),
        )
    }
}
