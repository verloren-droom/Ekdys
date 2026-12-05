//! Mailbox operations keep the selected server authoritative for the whole flow.
use super::*;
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

impl ServerProfile {
    pub fn email_public(
        &self,
        (operation, mailbox, proof): (
            email::Operation,
            &str,
            Zeroizing<[u8; email::REGISTRATION_PROOF_BYTES]>,
        ),
        control: &Control<'_>,
        code: impl FnMut(email::CodePrompt) -> Result<email::CodeAnswer, &'static str>,
        confirm: impl FnOnce(&Candidate) -> Result<[u8; 32], &'static str>,
        finished: impl FnOnce(
            email::Receipt,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        use ekdys_peer::account::registration::Platform;
        let (instance, deployment, port) = self
            .registration_selection()?
            .ok_or("server_registration_unavailable")?;
        let request = email::Request {
            version: 1,
            operation,
            instance,
            deployment,
            email: mailbox,
            user: None,
            password: None,
            platform: matches!(
                operation,
                email::Operation::Register | email::Operation::RegistrationApplication
            )
            .then(Platform::current),
        };
        request.validate()?;
        let (name, _) = self.endpoint()?;
        let address = std::net::SocketAddrV4::new(self.address()?, port);
        let client = self.registration_client()?;
        exchange(
            (&request, control, &|| control.check()),
            code,
            confirm,
            finished,
            |body, control| {
                let mut frame = Zeroizing::new(Vec::with_capacity(proof.len() + body.len()));
                frame.extend_from_slice(&*proof);
                frame.extend_from_slice(body);
                let control =
                    control.with_limit(email::MAX_REQUEST + email::REGISTRATION_PROOF_BYTES);
                client.converse(address, name, &control, |conversation| {
                    conversation.send(&frame)?;
                    conversation.receive()
                })
            },
        )
    }
}

fn exchange(
    (request, control, current): (
        &email::Request<'_>,
        &Control<'_>,
        &dyn Fn() -> Result<(), &'static str>,
    ),
    code: impl FnMut(email::CodePrompt) -> Result<email::CodeAnswer, &'static str>,
    confirm: impl FnOnce(&Candidate) -> Result<[u8; 32], &'static str>,
    finished: impl FnOnce(
        email::Receipt,
        &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str>,
    send: impl Fn(&[u8], &ekdys_peer::Control<'_>) -> Result<Zeroizing<Vec<u8>>, &'static str>,
) -> Result<(), &'static str> {
    let confirmation = email::Confirmation::default();
    let result = (|| {
        let receipt = email::execute_with(
            request,
            control.deadline,
            current,
            code,
            confirm,
            &confirmation,
            send,
        )?;
        current()?;
        finished(receipt, current).and(current())
    })();
    confirmation.result(result)
}
