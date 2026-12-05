//! Trusted selected Store; remote users cannot choose an owner or namespace.
use super::*;
use crate::accounts::AdministratorSession;
use ekdys_core::{Capability, Host};
use ekdys_media::{DecodeControl, MediaError, MediaRuntime, Preview, RecordSelection};
use ekdys_peer::account::{media as protocol, password};
use ekdys_storage::Store;
mod plugin;
pub use plugin::{PluginMediaAccess, PluginMediaEndpoint};

pub struct MediaAccess<'a> {
    pub runtime: &'a MediaRuntime,
    pub store: &'a mut Store,
    pub host: &'a Host,
}
pub struct SharedMediaAccess<'a> {
    pub directory: &'a mut UserDirectory,
    pub object: &'a SharedMediaObject,
    pub media: MediaAccess<'a>,
}
struct SharedRoute<'a> {
    object: &'a SharedMediaObject,
    issuer: ([u8; 16], [u8; 32]),
    current: &'a dyn Fn() -> Result<(), &'static str>,
}
struct Route<'a> {
    selected: &'a password::UserSelection,
    shared: Option<SharedRoute<'a>>,
}

impl AdministratorSession {
    /// Trusted assembly lends the original administrator current gate for this
    /// exact shared route. Neither this session nor its role grants Host access.
    pub fn serve_shared_media_preview(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        selected: &password::UserSelection,
        access: SharedMediaAccess<'_>,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), MediaError> {
        let issuer = self.policy_issuer();
        let mut outcome = Ok(());
        let gate = self.with_current(&|| check(control), |target, deployment, current| {
            let active = access.directory.active()?;
            active.require_administrator_target(target, deployment)?;
            active.current(current)?;
            outcome = access.directory.serve_preview(
                listener,
                pairing,
                Route {
                    selected,
                    shared: Some(SharedRoute {
                        object: access.object,
                        issuer,
                        current,
                    }),
                },
                access.media,
                network,
                control,
            );
            // Observe original administrator authority even when media failed.
            Ok(())
        });
        if let Err(code) = gate {
            let mut failure = MediaError::new(code, "account_authorize");
            failure.prior = outcome.err().map(Box::new);
            Err(failure)
        } else {
            outcome
        }
    }
}
fn wire(e: &MediaError) -> protocol::Failure {
    protocol::Failure {
        code: e.code.into(),
        stage: e.stage.into(),
        errno: e.errno,
        exit_status: e.exit_status,
        diagnostic_sha256: e.diagnostic_sha256.clone(),
        helper_code: e.helper_code.map(str::to_owned),
        prior: e.prior.as_ref().map(|e| Box::new(wire(e))),
    }
}
impl UserDirectory {
    pub fn serve_media_preview(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        selected: &password::UserSelection,
        access: MediaAccess<'_>,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), MediaError> {
        self.serve_preview(
            listener,
            pairing,
            Route {
                selected,
                shared: None,
            },
            access,
            network,
            control,
        )
    }

    fn serve_preview(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        route: Route<'_>,
        access: MediaAccess<'_>,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), MediaError> {
        let selected = route.selected;
        let control = control.until(network.deadline());
        self.require_current(&control)
            .map_err(|c| MediaError::new(c, "account_authorize"))?;
        self.selected_user(selected)
            .map_err(|c| MediaError::new(c, "account_authorize"))?;
        let user = format!("user:{}", encode_hex(&selected.user));
        if route.shared.is_none() && access.store.context().namespace() != user {
            return Err(MediaError::new(
                "account_media_namespace_denied",
                "account_authorize",
            ));
        }
        if !pairing.has_scope(protocol::SCOPE) {
            return Err(MediaError::new("peer_scope_mismatch", "account_authorize"));
        }
        let started = Instant::now();
        let mut failure = None;
        let result = listener.converse(pairing, &network.with_limit(4096), |conversation| {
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
                let request = protocol::Request::parse(&conversation.receive()?)?;
                let expires = match &route.shared {
                    Some(shared) => self.media_permission_deadline(
                        &selected.user,
                        shared.object,
                        &shared.issuer,
                    ),
                    None => Ok(control.deadline()),
                };
                let mut emitted = false;
                let mut decode_failure = None;
                let policy = |active: &Active| {
                    if let Some(shared) = &route.shared {
                        active.media_permission_deadline(
                            &selected.user,
                            shared.object,
                            &shared.issuer,
                        )?;
                    }
                    Ok(())
                };
                let outcome = self.with_checked_session(
                    &mut session,
                    &control,
                    &policy,
                    |identity, current| {
                        if identity.id() != user
                            || (route.shared.is_none()
                                && access.store.context().namespace() != identity.id())
                        {
                            return Err("account_media_namespace_denied");
                        }
                        let expires = expires?;
                        if let Some(shared) = &route.shared {
                            shared.object.validate(access.store, &request)?;
                        }
                        let current = || {
                            current()?;
                            if let Some(shared) = &route.shared {
                                (shared.current)()?;
                                if Instant::now() >= expires {
                                    return Err("user_media_permission_expired");
                                }
                            }
                            Ok(())
                        };
                        current()?;
                        let plugin = access.store.context().plugin().to_owned();
                        let media = access
                            .host
                            .begin_call(&plugin, Capability::MediaDecode)
                            .map_err(|e| e.code())?;
                        let read = access
                            .host
                            .begin_call(&plugin, Capability::StorageRead)
                            .map_err(|e| e.code())?;
                        let output = {
                            let current = || {
                                current()?;
                                conversation.check_release()?;
                                access
                                    .host
                                    .validate_call(&plugin, &media, Capability::MediaDecode)
                                    .map_err(|e| e.code())?;
                                access
                                    .host
                                    .validate_call(&plugin, &read, Capability::StorageRead)
                                    .map_err(|e| e.code())
                            };
                            access
                                .runtime
                                .preview_record(
                                    access.store,
                                    access.host,
                                    &RecordSelection::new(request.record(), request.revision())
                                        .map_err(|e| e.code)?,
                                    match request.profile() {
                                        protocol::Profile::Rgba => Preview::RgbaFrame,
                                        protocol::Profile::Pcm => Preview::MonoPcm,
                                    },
                                    &DecodeControl {
                                        deadline: control.deadline(),
                                        current: &current,
                                    },
                                )
                                .map_err(|e| {
                                    let code = e.code;
                                    decode_failure = Some(e);
                                    code
                                })?
                        };
                        let mut check = |conversation: &ekdys_peer::Conversation<'_, '_>| {
                            current()?;
                            conversation.check_release()?;
                            access
                                .host
                                .validate_call(&plugin, &media, Capability::MediaDecode)
                                .map_err(|e| e.code())?;
                            access.store.validate_record_read(
                                access.host,
                                &read,
                                request.record(),
                                Some(request.revision()),
                            )
                        };
                        check(conversation)?;
                        let header = request.header(output.len())?;
                        emitted = true;
                        conversation.send(&header)?;
                        for chunk in output.chunks(protocol::CHUNK_BYTES) {
                            check(conversation)?;
                            conversation.send(chunk)?;
                        }
                        check(conversation)?;
                        conversation.send(&[2])?;
                        check(conversation)?;
                        access
                            .host
                            .finish_call(&plugin, media, Capability::MediaDecode)
                            .map_err(|e| e.code())?;
                        access
                            .host
                            .finish_call(&plugin, read, Capability::StorageRead)
                            .map_err(|e| e.code())
                    },
                );
                if let Err(code) = outcome {
                    let e =
                        decode_failure.unwrap_or_else(|| MediaError::new(code, "account_deliver"));
                    failure = Some(e);
                    let encoded = if emitted {
                        None
                    } else {
                        Some(wire(failure.as_ref().expect("retained error")).bytes()?)
                    };
                    if let Some(encoded) = encoded {
                        conversation.send(&encoded)?;
                    } else {
                        return Err(code);
                    }
                }
                Ok(())
            })();
            session.logout();
            result
        });
        if let Err(code) = result {
            let mut e = MediaError::new(code, "account_transport");
            e.prior = failure.map(Box::new);
            failure = Some(e);
        }
        if let Err(code) = self.require_current(&control) {
            let mut e = MediaError::new(code, "account_authorize");
            e.prior = failure.map(Box::new);
            failure = Some(e);
        }
        match failure {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}
