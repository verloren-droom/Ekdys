//! Authenticated plugin selection; the original Engine retains Store and grants.
use super::*;
use crate::engine::{Engine, RequestControl};
use std::sync::atomic::AtomicBool;

pub struct PluginMediaAccess<'a> {
    pub engine: &'a mut Engine,
    pub runtime: &'a MediaRuntime,
}

/// A locally selected, single-use listener. The original actor lends its Engine;
/// this endpoint never creates a second Host, grant table or Store.
pub struct PluginMediaEndpoint {
    pub admission: ekdys_peer::admission::Admission,
    pub directory: UserDirectory,
    pub selected: password::UserSelection,
    pub listener: Listener,
    pub pairing: Pairing,
    pub runtime: MediaRuntime,
}
impl PluginMediaEndpoint {
    pub fn serve(
        mut self,
        engine: &mut Engine,
        deadline: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), &'static str> {
        let closed = AtomicBool::new(false);
        let control = MailControl::new(deadline, &closed).with_cancelled(cancelled);
        let network = Control::new(Instant::now(), cancelled).with_deadline(deadline);
        let result = self
            .directory
            .serve_plugin_media_preview(
                &self.listener,
                self.pairing,
                &self.selected,
                PluginMediaAccess {
                    engine,
                    runtime: &self.runtime,
                },
                &network,
                &control,
            )
            .map_err(|error| error.code);
        drop(self.listener);
        match (result, self.directory.close()) {
            (result, Ok(())) => result,
            (Err(code), Err(_)) if code.contains("unknown") => {
                Err("account_unknown_cleanup_failed")
            }
            (_, Err(_)) => Err("account_cleanup_failed"),
        }
    }
    pub fn close(self) -> Result<(), &'static str> {
        drop(self.listener);
        self.directory.close()
    }
}

impl UserDirectory {
    pub fn serve_plugin_media_preview(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        selected: &password::UserSelection,
        access: PluginMediaAccess<'_>,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), MediaError> {
        let control = control.until(network.deadline());
        let authorize = |code| MediaError::new(code, "account_authorize");
        self.require_current(&control).map_err(authorize)?;
        self.selected_user(selected).map_err(authorize)?;
        if self
            .active()
            .map_err(authorize)?
            .current_authority
            .is_none()
        {
            return Err(authorize("current_binding_required"));
        }
        if !pairing.has_scope(protocol::PLUGIN_SCOPE) {
            return Err(authorize("peer_scope_mismatch"));
        }
        let started = Instant::now();
        let mut failure = None;
        let result = listener.converse(
            pairing,
            &network.with_limit(protocol::CHUNK_BYTES),
            |conversation| {
                let mut session =
                    self.authenticate_password(conversation, selected, started, &control)?;
                let result = (|| {
                    self.remote_identity(
                        &mut session,
                        selected.user,
                        &password::identity(selected)?,
                        conversation,
                        &control,
                        &[],
                    )?;
                    let raw = conversation.receive()?;
                    let request = protocol::PluginRequest::new(
                        std::str::from_utf8(&raw)
                            .map_err(|_| "peer_media_protocol")?
                            .to_owned(),
                    )?;
                    let mut emitted = false;
                    let outcome = self.with_session(&mut session, &control, |identity, current| {
                        let closed = AtomicBool::new(false);
                        let shutdown = AtomicBool::new(false);
                        let cancelled = || control.check().is_err();
                        let request_control = RequestControl::new(
                            &closed,
                            control.deadline(),
                            &shutdown,
                            control.deadline(),
                        )
                        .with_commit(current)
                        .observe_cancellation(&cancelled);
                        let result = access.engine.deliver_own_media(
                            identity.id(),
                            request.as_str(),
                            access.runtime,
                            &request_control,
                            |selection, output, check| {
                                let deliver = |code| MediaError::new(code, "account_deliver");
                                check().map_err(deliver)?;
                                let header =
                                    request.header(selection, output.len()).map_err(deliver)?;
                                emitted = true;
                                conversation.send(&header).map_err(deliver)?;
                                for chunk in output.chunks(protocol::CHUNK_BYTES) {
                                    check().map_err(deliver)?;
                                    conversation.send(chunk).map_err(deliver)?;
                                }
                                check().map_err(deliver)?;
                                conversation.send(&[2]).map_err(deliver)?;
                                check().map_err(deliver)
                            },
                        );
                        if let Err(error) = result {
                            failure = Some(error);
                        }
                        Ok(())
                    });
                    outcome?;
                    if let Some(error) = &failure {
                        if emitted {
                            return Err(error.code);
                        }
                        // A rejected/retired identity must not receive even diagnostics.
                        self.with_session(&mut session, &control, |_, current| {
                            current()?;
                            conversation
                                .send(&wire(failure.as_ref().expect("retained error")).bytes()?)
                        })?;
                    }
                    Ok(())
                })();
                session.logout();
                result
            },
        );
        if let Err(code) = result {
            let mut error = MediaError::new(code, "account_transport");
            error.prior = failure.map(Box::new);
            failure = Some(error);
        }
        if let Err(code) = self.require_current(&control) {
            let mut error = authorize(code);
            error.prior = failure.map(Box::new);
            failure = Some(error);
        }
        failure.map_or(Ok(()), Err)
    }
}
