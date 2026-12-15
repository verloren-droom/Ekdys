//! The original administrator owns authentication; trusted service owners execute fixed actions.
use super::resume::AdministratorLogins;
use super::*;
use ekdys_peer::{
    Control, Listener, Pairing,
    account::{management as protocol, password},
};
use std::{cell::Cell, time::Instant};

#[derive(Default)]
struct ManagementExchange {
    submitted: Cell<bool>,
    authenticated: Cell<bool>,
}

impl AdministratorOwner {
    pub fn serve_management(
        self,
        listener: &Listener,
        pairing: Pairing,
        network: &Control<'_>,
        mut manage: impl FnMut(
            protocol::Action,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<serde_json::Value, &'static str>,
    ) -> Result<Self, &'static str> {
        if !pairing.has_scope(protocol::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        let mut owner = Some(self);
        let exchange = ManagementExchange::default();
        let result = listener.converse(
            pairing,
            &network.with_limit(protocol::MAX_BYTES),
            |conversation| {
                Self::management(
                    &mut owner,
                    conversation,
                    network,
                    &exchange,
                    None,
                    &mut manage,
                )
            },
        );
        result.map_err(|code| management_error(code, exchange.submitted.get()))?;
        owner.ok_or("account_session_closed")
    }
    pub fn serve_management_next(
        owner: &mut Option<Self>,
        service: &mut ekdys_peer::Service<'_>,
        mut manage: impl FnMut(
            protocol::Action,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<serde_json::Value, &'static str>,
    ) -> Result<(), &'static str> {
        if !(service.has_scope(protocol::SCOPE) || service.has_scope(protocol::PASSWORD_SCOPE))
            || !service.has_source_restriction()
        {
            return Err("account_admission_required");
        }
        let exchange = ManagementExchange::default();
        let resumable = service.has_scope(protocol::PASSWORD_SCOPE);
        let mut ticket = owner
            .as_mut()
            .map(|current| std::mem::take(&mut current.login_tickets))
            .unwrap_or_default();
        ticket.expire();
        let result = service.converse_next(
            ekdys_peer::account::plugins::MAX_ATTACHMENT_FRAME_BYTES,
            |conversation, network| {
                Self::management(
                    owner,
                    conversation,
                    network,
                    &exchange,
                    resumable.then_some(&mut ticket),
                    &mut manage,
                )
            },
        );
        if resumable {
            service.finish_management_admission(
                exchange.authenticated.get(),
                result.is_err() && result != Err("peer_service_wakeup"),
            )?;
        }
        if let Some(owner) = owner.as_mut() {
            owner.login_tickets = ticket;
        }
        result.map_err(|code| management_error(code, exchange.submitted.get()))
    }

    fn management(
        owner: &mut Option<Self>,
        conversation: &mut ekdys_peer::Conversation<'_, '_>,
        network: &Control<'_>,
        exchange: &ManagementExchange,
        mut ticket: Option<&mut AdministratorLogins>,
        manage: &mut impl FnMut(
            protocol::Action,
            &dyn Fn() -> Result<(), &'static str>,
        ) -> Result<serde_json::Value, &'static str>,
    ) -> Result<(), &'static str> {
        let resumable = ticket.is_some();
        let active = owner.as_ref().ok_or("account_session_closed")?;
        let current = active.current_selection();
        let selected = password::UserSelection::new(
            &encode_hex(&current.instance),
            &encode_hex(&current.deployment),
            active.id(),
        )?;
        active.require_bound(&|| network.check_release())?;
        let started = Instant::now();

        let frame = conversation.receive()?;
        if ticket.is_some()
            && password::accept_probe(&frame, &selected.instance, &selected.deployment)?
        {
            active.require_bound(&|| network.check_release())?;
            return conversation.send(&frame);
        }
        let mailbox = if ticket.is_some() {
            password::MailboxLogin::parse(&frame)?
        } else {
            None
        };
        let candidate = match &mailbox {
            Some(login)
                if login.selection.instance == selected.instance
                    && login.selection.deployment == selected.deployment =>
            {
                &login.selection
            }
            None if password::UserSelection::parse(&frame)? == selected => &selected,
            _ => return Err("account_unauthorized"),
        };
        active.require_bound(&|| network.check_release())?;
        conversation.send(&password::challenge(
            candidate,
            &conversation.account_binding()?,
        )?)?;
        let raw = conversation.receive()?;
        let credential = password::Credential::parse(&raw, ticket.is_some())?;
        let name_matches = mailbox.as_ref().is_none_or(|login| {
            credential.password().is_some()
                && active.login_mailbox.as_deref().is_some_and(|name| {
                    ekdys_peer::account::email::same_mailbox(name, login.mailbox)
                })
        });
        use password::Credential;
        let (expires, participant) = match &credential {
            Credential::Resume(key) | Credential::Revoke(key) => ticket
                .as_deref()
                .ok_or("account_unauthorized")?
                .authenticate(key, matches!(credential, Credential::Resume(_)))?,
            _ => (started + ADMINISTRATOR_SESSION_TTL, false),
        };
        let mut session = Self::enter_selected(owner, credential.password(), expires, &|| {
            network.check_release()
        })?;
        if !name_matches {
            *owner = Some(session.into_owner(&|| network.check_release())?);
            return Err("account_unauthorized");
        }
        let result = (|| {
            session.management_current(network, resumable, |current| {
                current()?;
                conversation.send(&protocol::identity(&selected)?)
            })?;
            let request = protocol::Request::parse(&conversation.receive_management_request()?)?;
            if participant != matches!(request.action, protocol::Action::Participant(_)) {
                return Err("account_confirmation_invalid");
            }
            if matches!(credential, Credential::Revoke(_))
                && request.action != protocol::Action::Status
            {
                return Err("account_confirmation_invalid");
            }
            let confirmation = request.confirmation(&selected)?;
            if request.action.changes_state() {
                conversation.send(&confirmation)?;
                let confirmed = conversation.receive()?;
                let password_length = if credential.password().is_some() {
                    64
                } else {
                    0
                };
                if confirmed.len() != 32 + password_length || confirmed[..32] != confirmation {
                    return Err("account_confirmation_invalid");
                }
                if password_length != 0 {
                    let password = std::str::from_utf8(&confirmed[32..])
                        .map_err(|_| "account_unauthorized")?;
                    if resumable {
                        session
                            .confirm_management_password(password, &|| network.check_release())?;
                    } else {
                        session.reauthenticate(password, &|| network.check_release())?;
                    }
                }
            }
            let status = request.action == protocol::Action::Status
                && !matches!(credential, Credential::Revoke(_));
            let mailbox = if status {
                session.login_mailbox.clone()
            } else {
                None
            };
            session.management_current(network, resumable, |current| {
                current()?;
                exchange.authenticated.set(true);
                exchange.submitted.set(request.action.changes_state());
                let frame_limit = request.size_limit();
                let mut result = match request.action {
                    protocol::Action::Participant(protocol::Participant::Presence {
                        platform,
                        connection_status,
                    }) => {
                        let Credential::Resume(key) = &credential else {
                            return Err("account_unauthorized");
                        };
                        let directory = ticket.as_deref_mut().ok_or("account_unauthorized")?;
                        let listing = directory.presence(
                            &encode_hex(&selected.user),
                            key,
                            platform,
                            connection_status,
                        )?;
                        serde_json::json!({"state":"presence","listing":listing})
                    }
                    protocol::Action::Participant(protocol::Participant::Connection {
                        request,
                    }) => {
                        let Credential::Resume(key) = &credential else {
                            return Err("account_unauthorized");
                        };
                        let directory = ticket.as_deref_mut().ok_or("account_unauthorized")?;
                        let connection =
                            directory.connection(&encode_hex(&selected.user), key, &request)?;
                        serde_json::json!({"state":"connection","connection":connection})
                    }
                    protocol::Action::Participant(protocol::Participant::Check) => {
                        serde_json::json!({
                            "state":"authenticated",
                            "attachmentPages":true,
                            "devices":true,
                            "deviceConnections":true
                        })
                    }
                    action => manage(action, current)?,
                };
                let fields = result
                    .as_object_mut()
                    .ok_or("account_management_result_invalid")?;
                if let Some(mailbox) = mailbox {
                    fields.insert("accountMailbox".into(), mailbox.as_str().into());
                }
                let response = protocol::response(&confirmation, &result, frame_limit)?;
                current()?;
                conversation.send_management_response(&response)?;
                current()
            })
        })();
        match result {
            Ok(()) => {
                // The response was already checked against the request deadline.
                // Returning the deployment owner requires a separate current-state check.
                *owner = Some(session.into_owner(&|| {
                    if resumable {
                        Ok(())
                    } else {
                        network.check_release()
                    }
                })?);
                if let Some(ticket) = ticket.take() {
                    match credential {
                        Credential::Remember(_, key) => ticket.remember(&key, expires),
                        Credential::Revoke(key) => ticket.revoke(&key),
                        _ => {}
                    }
                }
                Ok(())
            }
            Err(error)
                if (!exchange.submitted.get() || resumable)
                    && matches!(
                        error,
                        "peer_transport_failed"
                            | "peer_payload_too_large"
                            | "account_unauthorized"
                            | "peer_deadline_exceeded"
                            | "account_confirmation_invalid"
                            | "account_connection_invalid"
                            | "peer_account_protocol"
                            | "peer_management_protocol"
                    ) =>
            {
                *owner = Some(session.into_owner(&|| Ok(()))?);
                Err(error)
            }
            Err(error) => {
                session.logout();
                Err(error)
            }
        }
    }
}

impl AdministratorSession {
    fn management_current<T>(
        &mut self,
        network: &Control<'_>,
        resumable: bool,
        operation: impl FnOnce(&dyn Fn() -> Result<(), &'static str>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        if !resumable {
            return self.with_current(&|| network.check_release(), |_, _, current| {
                operation(current)
            });
        }
        // The per-request network gate still guards domain work and delivery.
        // An interrupted conversation can return the owner only after the
        // separate current-state check and lease release succeed.
        self.with_current(&|| Ok(()), |_, _, authority| {
            let outcome = operation(&|| {
                network.check_release()?;
                authority()?;
                network.check_release()
            });
            match outcome {
                // The outer gate separately validates the record, authority and
                // lease release. Refusing one remote frame must not retire it.
                Err(
                    "peer_transport_failed"
                    | "peer_deadline_exceeded"
                    | "peer_payload_too_large"
                    | "account_confirmation_invalid"
                    | "account_connection_invalid"
                    | "peer_account_protocol"
                    | "peer_management_protocol",
                ) => Ok(outcome),
                _ => outcome.map(Ok),
            }
        })?
    }
}

fn management_error(code: &'static str, submitted: bool) -> &'static str {
    if !submitted {
        return code;
    }
    if code.contains("cleanup_failed") {
        "account_management_unknown_cleanup_failed"
    } else {
        "account_management_unknown"
    }
}
