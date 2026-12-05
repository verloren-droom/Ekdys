//! The original directory alone answers live device status; no replica/table.
use super::*;
use ekdys_peer::{Control, Listener, Pairing, account::StatusQuery};

pub(super) fn fresh_instance() -> Result<[u8; 32], &'static str> {
    let mut value = [0; 32];
    SystemRandom::new()
        .fill(&mut value)
        .map_err(|_| "user_authority_random")?;
    if value == [0; 32] {
        return Err("user_authority_random");
    }
    Ok(value)
}
impl UserDirectory {
    /// Public independent selection, delivered by the trusted deployment owner.
    /// Never adopt this value from a network status response.
    pub fn authority_instance(&self) -> Result<String, &'static str> {
        Ok(encode_hex(&self.active()?.authority_instance))
    }
    pub fn device_status(
        &mut self,
        query: &[u8],
        control: &MailControl<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        self.require_current(control)?;
        let query = StatusQuery::parse(query)?;
        let expected = query.selection();
        let active = self.active()?;
        let current = expected.instance == active.authority_instance
            && expected.deployment == active.deployment
            && active.users.iter().any(|user| {
                user.id == expected.user
                    && user.enabled
                    && user
                        .devices
                        .contains(&Device::signing_key(expected.generation, expected.key))
            });
        let revision = active.revision;
        self.require_current(control)?;
        Ok(query.response(current, revision))
    }
    /// Trusted assembly selects the listener and authenticated caller. No remote
    /// request can select a file, unlock a directory, revoke or grant a role.
    pub fn serve_device_status(
        &mut self,
        listener: &Listener,
        pairing: Pairing,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.require_current(control)?;
        if !pairing.has_scope(ekdys_peer::account::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        listener.respond(pairing, &network.with_limit(256), |request| {
            self.device_status(request, control)
        })
    }

    /// An ordinary local session may expose only its own device status. This
    /// consumer never turns a user login into directory-wide management power.
    pub fn serve_user_device_status(
        &mut self,
        session: &mut UserSession,
        listener: &Listener,
        pairing: Pairing,
        network: &Control<'_>,
        control: &MailControl<'_>,
    ) -> Result<(), &'static str> {
        self.with_session(session, control, |_, current| current())?;
        if !pairing.has_scope(ekdys_peer::account::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        listener.respond(pairing, &network.with_limit(256), |request| {
            let query = StatusQuery::parse(request)?;
            self.with_session(session, control, |identity, current| {
                let user = identity.id().strip_prefix("user:").and_then(parse_hex);
                if user != Some(query.selection().user) {
                    return Err("account_unauthorized");
                }
                current()
            })?;
            let response = self.device_status(request, control)?;
            self.with_session(session, control, |_, current| {
                current()?;
                Ok(response)
            })
        })
    }
}
