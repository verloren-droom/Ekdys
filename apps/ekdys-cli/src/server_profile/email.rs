//! Mailbox registration and recovery use the selected TLS endpoint for every step.

use super::{Control, ServerProfile};
use ekdys_peer::account::{Candidate, email};
use zeroize::Zeroizing;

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

pub(crate) fn exchange(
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
