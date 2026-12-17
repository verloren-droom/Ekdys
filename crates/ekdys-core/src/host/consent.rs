//! Trusted, process-local consent for one optional client operation. No grant
//! registry, reusable allowance or plugin-facing approval token is created.
use super::{CallTicket, Capability, Consent, Host, HostError, Plugin};
use crate::{Permission, manifest::MAX_PERMISSIONS};
use std::time::{Duration, Instant};

const MAX_CONSENT: Duration = Duration::from_secs(60);

/// Opaque and non-cloneable. Owning a request never authorizes execution.
pub struct ConsentRequest {
    ticket: CallTicket,
    deadline: Instant,
}

#[cfg(test)]
mod tests;

impl Host {
    /// Trusted control only, after checking the original user interaction.
    /// The eventual approval belongs to this operation, never a general grant.
    pub fn request_once(
        &self,
        id: &str,
        capability: Capability,
        deadline: Instant,
    ) -> Result<ConsentRequest, HostError> {
        let p = self.optional_client_permission(id, capability)?;
        if p.denied.contains(&capability) {
            return Err(HostError::PermissionDenied);
        }
        deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero() && *remaining <= MAX_CONSENT)
            .ok_or(HostError::InvalidLifetime)?;
        Ok(ConsentRequest {
            ticket: CallTicket {
                host: self.identity,
                plugin: id.into(),
                generation: p.generation,
                capability,
                once_expires: None,
            },
            deadline,
        })
    }

    fn optional_client_permission(
        &self,
        id: &str,
        capability: Capability,
    ) -> Result<&Plugin, HostError> {
        let p = self.authorized(id, capability, true)?;
        if !capability.client_only()
            || p.manifest
                .permissions
                .iter()
                .any(|permission| permission.capability == capability && permission.required)
        {
            return Err(HostError::InvalidPolicy);
        }
        Ok(p)
    }

    fn pending(&self, request: &ConsentRequest) -> Result<&Plugin, HostError> {
        let ticket = &request.ticket;
        if ticket.host != self.identity
            || self
                .plugins
                .get(&ticket.plugin)
                .is_none_or(|p| p.generation != ticket.generation)
        {
            return Err(HostError::StaleTicket);
        }
        if Instant::now() >= request.deadline {
            return Err(HostError::PermissionDenied);
        }
        let p = self.optional_client_permission(&ticket.plugin, ticket.capability)?;
        if p.denied.contains(&ticket.capability) {
            return Err(HostError::PermissionDenied);
        }
        Ok(p)
    }

    /// Current manifest data for a trusted consent surface; never a cached or
    /// plugin-supplied identity/purpose. Rendering still must escape plain text.
    pub fn inspect_consent(
        &self,
        request: &ConsentRequest,
    ) -> Result<(&str, &Permission), HostError> {
        let p = self.pending(request)?;
        let permission = p
            .manifest
            .permissions
            .iter()
            .find(|p| p.capability == request.ticket.capability)
            .ok_or(HostError::Undeclared)?;
        Ok((&p.manifest.name, permission))
    }

    /// Atomically consume the original application request on this Host owner.
    /// No other invocation can take the approval. Denial is sticky until an
    /// explicit trusted reset/decision; abandoning an approved ticket refunds
    /// nothing. Callers still own OS consent, cancellation and execution.
    pub fn resolve_once(
        &mut self,
        request: ConsentRequest,
        consent: Consent,
        execution_deadline: Instant,
    ) -> Result<CallTicket, HostError> {
        let [ticket] = self.resolve_consents([(request, consent)], execution_deadline)?;
        ticket.ok_or(HostError::PermissionDenied)
    }

    /// One trusted selection, with a separate explicit decision for each item.
    /// Validate the entire bounded array before committing any decision. Pure
    /// approval consumes only these requests, preserving unrelated work; a
    /// denial revokes old work once and binds selected tickets to that revision.
    /// Arrays avoid a heap-backed batch registry or allocation on the single
    /// operation path. No SDK/GUI value can construct these opaque requests.
    pub fn resolve_consents<const N: usize>(
        &mut self,
        requests: [(ConsentRequest, Consent); N],
        execution_deadline: Instant,
    ) -> Result<[Option<CallTicket>; N], HostError> {
        if N == 0 || N > MAX_PERMISSIONS {
            return Err(HostError::InvalidPolicy);
        }
        let first = &requests[0].0.ticket;
        let now = Instant::now();
        for (index, (request, consent)) in requests.iter().enumerate() {
            self.pending(request)?;
            if request.ticket.plugin != first.plugin
                || requests[..index]
                    .iter()
                    .any(|(previous, _)| previous.ticket.capability == request.ticket.capability)
            {
                return Err(HostError::InvalidPolicy);
            }
            if *consent == Consent::Allow
                && (execution_deadline <= now || execution_deadline > request.deadline)
            {
                return Err(HostError::InvalidLifetime);
            }
        }
        let revoking = requests
            .iter()
            .any(|(_, consent)| *consent == Consent::Deny);
        let generation = if revoking {
            self.allocate_generation()?
        } else {
            first.generation
        };
        if revoking {
            let plugin = self
                .plugins
                .get_mut(&first.plugin)
                .expect("validated plugin must exist");
            plugin.generation = generation;
            for (request, consent) in &requests {
                if *consent == Consent::Deny {
                    let capability = request.ticket.capability;
                    plugin.grants.remove(&capability);
                    if !plugin.denied.contains(&capability) {
                        plugin.denied.push(capability);
                    }
                }
            }
        }
        Ok(requests.map(|(request, consent)| {
            (consent == Consent::Allow).then(|| {
                let mut ticket = request.ticket;
                ticket.generation = generation;
                ticket.once_expires = Some(execution_deadline);
                ticket
            })
        }))
    }

    /// Only for a new, explicit trusted user action. Clears a denial, issues no
    /// grant, and invalidates every outstanding request/ticket for this plugin.
    pub fn reset_consent(&mut self, id: &str, capability: Capability) -> Result<(), HostError> {
        let p = self.optional_client_permission(id, capability)?;
        if !p.denied.contains(&capability) {
            return Ok(());
        }
        let generation = self.allocate_generation()?;
        let p = self.plugins.get_mut(id).ok_or(HostError::Missing)?;
        p.generation = generation;
        p.denied.retain(|denied| *denied != capability);
        Ok(())
    }
}
