//! Scope admission and lifetime belong to the authenticated account connection.
use super::*;
#[cfg(test)]
use crate::engine::{Engine, RequestControl};
use crate::{Command, queue::Sender};
mod dispatch;
pub use dispatch::AccountData;
use ekdys_peer::account::plugins as protocol;
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::AtomicBool;
use subtle::ConstantTimeEq;

/// The trusted assembly selects one application and its input for an exact
/// client package. The Engine remains with its existing owner.
pub struct PluginApplication<'a> {
    target: ApplicationTarget<'a>,
    package: protocol::PackageDigest,
    registered_accounts: bool,
}

enum ApplicationTarget<'a> {
    #[cfg(test)]
    Direct {
        engine: &'a mut Engine,
        application: &'a str,
        action: &'a str,
    },
    Actor {
        bus: &'a Sender<Command>,
        application: &'a Arc<str>,
        action: &'a Arc<str>,
    },
}

impl<'a> PluginApplication<'a> {
    #[cfg(test)]
    pub fn new(
        engine: &'a mut Engine,
        package: protocol::PackageDigest,
        application: &'a str,
        action: &'a str,
    ) -> Self {
        Self {
            target: ApplicationTarget::Direct {
                engine,
                application,
                action,
            },
            package,
            registered_accounts: false,
        }
    }

    pub fn for_actor(
        bus: &'a Sender<Command>,
        package: protocol::PackageDigest,
        application: &'a Arc<str>,
        action: &'a Arc<str>,
    ) -> Self {
        Self {
            target: ApplicationTarget::Actor {
                bus,
                application,
                action,
            },
            package,
            registered_accounts: false,
        }
    }

    pub fn with_registered_accounts(mut self, enabled: bool) -> Self {
        self.registered_accounts = enabled;
        self
    }

    pub(super) fn admitted_by(&self, policy: &PluginSessionPolicy) -> bool {
        policy.admits(&self.package, false)
    }
}

/// A deployment supervisor explicitly admits package digests on authenticated
/// account connections. Local runtime authorization is owned separately.
#[derive(Default)]
pub struct PluginSessionPolicy(Vec<Admission>);

struct Admission {
    package: protocol::PackageDigest,
    background: bool,
    profile: bool,
}

impl PluginSessionPolicy {
    pub(super) fn enabled(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn read(input: &mut impl std::io::Read) -> Result<Self, &'static str> {
        let read_error = |_| "account_plugin_policy_invalid";
        let mut count = [0];
        input.read_exact(&mut count).map_err(read_error)?;
        let count = usize::from(count[0]);
        if count > protocol::MAX_SESSIONS {
            return Err("account_plugin_policy_invalid");
        }
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let mut entry = [0; protocol::OPEN_BYTES];
            input.read_exact(&mut entry).map_err(read_error)?;
            let [digest @ .., flags] = entry;
            if digest == protocol::PackageDigest::default()
                || flags & !0b11 != 0
                || entries
                    .iter()
                    .any(|other: &Admission| other.package == digest)
            {
                return Err("account_plugin_policy_invalid");
            }
            entries.push(Admission {
                package: digest,
                background: flags & 1 != 0,
                profile: flags & 2 != 0,
            });
        }
        Ok(Self(entries))
    }

    pub fn admits(&self, digest: &protocol::PackageDigest, background: bool) -> bool {
        self.0
            .iter()
            .any(|entry| &entry.package == digest && (!background || entry.background))
    }
}

struct Lease {
    package: protocol::PackageDigest,
    id: Zeroizing<protocol::SessionId>,
    background: bool,
}

pub(super) struct PluginSessions<'a> {
    policy: &'a PluginSessionPolicy,
    leases: Vec<Lease>,
    foreground: bool,
}

impl<'a> PluginSessions<'a> {
    pub(super) fn new(policy: &'a PluginSessionPolicy) -> Self {
        Self {
            policy,
            leases: Vec::new(),
            foreground: true,
        }
    }

    pub(super) fn respond(
        &mut self,
        prefix: [u8; 2],
        conversation: &mut Conversation<'_, '_>,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let request = conversation.receive()?;
        current()?;
        let mut response = Zeroizing::new(prefix.to_vec());
        match prefix[1] {
            protocol::OPEN => {
                let (package, background) = protocol::parse_open(&request)?;
                match self.open(*package, background)? {
                    protocol::OpenReply::Opened(id) => {
                        response.push(protocol::OPENED);
                        response.extend_from_slice(id);
                    }
                    protocol::OpenReply::Denied => response.push(protocol::OPEN_DENIED),
                    protocol::OpenReply::PackageNotSelected => {
                        response.push(protocol::OPEN_PACKAGE_NOT_SELECTED)
                    }
                    protocol::OpenReply::ServiceUnavailable => {
                        response.push(protocol::OPEN_SERVICE_UNAVAILABLE)
                    }
                }
            }
            protocol::CHECK | protocol::CLOSE => {
                let (package, id) = protocol::parse_session(&request)?;
                let found = self.find(package, id);
                if prefix[1] == protocol::CLOSE
                    && let Some(index) = found
                {
                    self.leases.swap_remove(index);
                }
                response.push(u8::from(found.is_some()));
            }
            protocol::FOREGROUND => {
                let [value] = request.as_slice() else {
                    return Err("account_plugin_protocol");
                };
                self.foreground = protocol::flag(*value)?;
                if !self.foreground {
                    self.leases.retain(|lease| lease.background);
                }
                response.push(1);
            }
            _ => return Err("account_plugin_protocol"),
        }
        current()?;
        conversation.send(&response)
    }

    fn find(&self, package: &protocol::PackageDigest, id: &protocol::SessionId) -> Option<usize> {
        self.leases
            .iter()
            .position(|lease| &lease.package == package && bool::from(lease.id.ct_eq(id)))
    }

    pub(super) fn permits_profile(&self, request: &[u8]) -> bool {
        protocol::parse_session(request).is_ok_and(|(package, lease)| {
            self.find(package, lease).is_some()
                && self
                    .policy
                    .0
                    .iter()
                    .any(|entry| &entry.package == package && entry.profile)
        })
    }

    pub(super) fn call(
        &self,
        request: &[u8],
        attachment: bool,
        deadline: Instant,
        identity: &UserIdentity,
        current: &dyn Fn() -> Result<(), &'static str>,
        application: Option<&mut PluginApplication<'_>>,
    ) -> protocol::CallReply {
        match (
            protocol::parse_account_call(request, attachment),
            application,
        ) {
            (Ok((package, lease, value)), Some(route))
                if package == &route.package && self.find(package, lease).is_some() =>
            {
                match &mut route.target {
                    #[cfg(test)]
                    ApplicationTarget::Direct {
                        engine,
                        application,
                        action,
                    } => {
                        let Ok(subject) = crate::subjects::account_subject(identity.id()) else {
                            return protocol::CallReply::Rejected;
                        };
                        let stopped = AtomicBool::new(false);
                        let control = RequestControl::new(&stopped, deadline, &stopped, deadline)
                            .with_commit(current);
                        dispatch::reply(engine.dispatch_selected_data(
                            &subject,
                            application,
                            action,
                            value,
                            &control,
                        ))
                    }
                    ApplicationTarget::Actor {
                        bus,
                        application,
                        action,
                    } => AccountData::submit(
                        bus,
                        identity.id().to_owned(),
                        route.registered_accounts,
                        (application, action),
                        value,
                        deadline,
                        current,
                    ),
                }
            }
            (Err(_), _) => protocol::CallReply::Rejected,
            _ => protocol::CallReply::Denied,
        }
    }

    fn open(
        &mut self,
        package: protocol::PackageDigest,
        background: bool,
    ) -> Result<protocol::OpenReply<&protocol::SessionId>, &'static str> {
        use protocol::OpenReply;
        if !self.policy.enabled() {
            return Ok(OpenReply::ServiceUnavailable);
        }
        if !self.policy.admits(&package, false) {
            return Ok(OpenReply::PackageNotSelected);
        }
        if !self.policy.admits(&package, background) || !self.foreground && !background {
            return Ok(OpenReply::Denied);
        }
        if let Some(index) = self
            .leases
            .iter()
            .position(|lease| lease.package == package)
        {
            let lease = &self.leases[index];
            return Ok(if lease.background == background {
                OpenReply::Opened(&lease.id)
            } else {
                OpenReply::Denied
            });
        }
        if self.leases.len() == protocol::MAX_SESSIONS {
            return Ok(OpenReply::Denied);
        }
        let mut id = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(&mut *id)
            .map_err(|_| "account_plugin_random")?;
        if *id == [0; 32] || self.leases.iter().any(|lease| lease.id == id) {
            return Err("account_plugin_random");
        }
        self.leases.push(Lease {
            package,
            id,
            background,
        });
        Ok(OpenReply::Opened(
            &self.leases.last().expect("inserted lease").id,
        ))
    }
}
