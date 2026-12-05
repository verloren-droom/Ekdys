//! Password-only self-service; the original directory owns every mutation.
use super::*;
use ekdys_peer::account::{devices as protocol, password};
#[derive(Clone, Copy)]
pub enum DeviceChangePhase {
    Prepared,
    Committed,
}
impl UserDirectory {
    pub fn serve_device_management(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        selected: &password::UserSelection,
        network: &Control<'_>,
        control: &MailControl<'_>,
        mut observe: impl FnMut(&protocol::Candidate, DeviceChangePhase) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.require_current(control)?;
        self.selected_user(selected)?;
        if !pairing.has_scope(protocol::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        let committed = std::cell::Cell::new(false);
        let started = Instant::now();
        let result = listener
            .converse(pairing, &network.with_limit(4096), |conversation| {
                let mut session =
                    self.authenticate_password(conversation, selected, started, control)?;
                let result = (|| {
                    self.remote_identity(
                        &mut session,
                        selected.user,
                        &password::identity(selected)?,
                        conversation,
                        control,
                        &[],
                    )?;
                    let request = protocol::Request::parse(&conversation.receive()?)?;
                    let prepared = match request {
                        protocol::Request::Register(key) => {
                            let enrollment = self.prepare_device_registration(
                                &mut session,
                                &encode_hex(&key),
                                control,
                            )?;
                            let binding = conversation.account_binding()?;
                            conversation.send(&enrollment.remote_message(&binding)?)?;
                            let signature = conversation.receive()?;
                            enrollment.prove_remote(
                                &binding,
                                signature
                                    .as_slice()
                                    .try_into()
                                    .map_err(|_| "account_unauthorized")?,
                            )?
                        }
                        protocol::Request::Revoke(generation) => {
                            self.prepare_device_revocation(&mut session, generation, control)?
                        }
                    };
                    let candidate = protocol::Candidate {
                        operation: request.operation(),
                        hash: parse_hex(prepared.candidate().record_hash()).expect("own digest"),
                        revision: prepared.candidate().revision(),
                        generation: prepared.generation(),
                    };
                    conversation.check_release()?;
                    observe(&candidate, DeviceChangePhase::Prepared)?;
                    conversation.send(&candidate.bytes()?)?;
                    let confirmation = conversation.receive()?;
                    if confirmation.as_slice() != candidate.hash {
                        return Err("user_directory_confirmation");
                    }
                    // Cancellation and local supervisor loss are checked before
                    // entering the original checked, synchronous publication.
                    conversation.check_release()?;
                    prepared.commit_guarded(&encode_hex(&candidate.hash), &|| {
                        conversation.check_release()
                    })?;
                    committed.set(true);
                    self.with_session(&mut session, control, |_, current| {
                        current()?;
                        observe(&candidate, DeviceChangePhase::Committed)?;
                        current()?;
                        conversation.send(&candidate.bytes()?)
                    })
                })();
                session.logout();
                result
            })
            .and_then(|()| self.require_current(control));
        result.map_err(|error| {
            if committed.get() {
                if error.contains("cleanup_failed") {
                    "user_devices_unknown_cleanup_failed"
                } else {
                    "user_devices_unknown"
                }
            } else {
                error
            }
        })
    }
}
