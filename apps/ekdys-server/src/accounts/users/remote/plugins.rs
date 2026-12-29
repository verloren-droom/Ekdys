//! Scope admission and lifetime belong to the authenticated account connection.
use super::*;
#[cfg(test)]
use crate::engine::{Engine, RequestControl};
use crate::{Command, queue::Sender};
mod dispatch;
pub use dispatch::AccountData;
use ekdys_peer::account::plugins::{self as protocol, CallReply};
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

    fn invoke(
        &mut self,
        caller: &mut Caller<'_, '_>,
        value: &str,
    ) -> Result<CallReply, &'static str> {
        match &mut self.target {
            #[cfg(test)]
            ApplicationTarget::Direct {
                engine,
                application,
                action,
            } => caller.directory.with(caller.control, |owner| {
                owner.with_session(caller.session, caller.control, |identity, current| {
                    let Ok(subject) = crate::subjects::account_subject(identity.id()) else {
                        return Ok(CallReply::Rejected);
                    };
                    let stopped = AtomicBool::new(false);
                    let control =
                        RequestControl::new(&stopped, caller.deadline, &stopped, caller.deadline)
                            .with_commit(current);
                    Ok(dispatch::reply(engine.dispatch_selected_data(
                        &subject,
                        application,
                        action,
                        value,
                        &control,
                    )))
                })
            }),
            ApplicationTarget::Actor {
                bus,
                application,
                action,
            } => AccountData::submit(
                bus,
                self.registered_accounts,
                (application, action),
                value,
                caller,
            ),
        }
    }
}

/// A call borrows the connection's unique session. The actor only gets the ID.
pub(super) struct Caller<'a, 'd> {
    pub(super) directory: &'a mut DirectoryAccess<'d>,
    pub(super) session: &'a mut UserSession,
    pub(super) control: &'a MailControl<'a>,
    pub(super) deadline: Instant,
}

impl Caller<'_, '_> {
    fn authorize<T>(
        &mut self,
        operation: impl FnOnce(&UserIdentity) -> T,
    ) -> Result<T, &'static str> {
        self.directory.with(self.control, |owner| {
            let identity = owner.current_identity(self.session, self.control)?;
            Ok(operation(identity))
        })
    }

    fn deliver(
        self,
        mut reply: CallReply,
        attachment: bool,
        send: impl FnOnce(CallReply) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        if !attachment
            && matches!(&reply, CallReply::Read(value) if value.len() > protocol::MAX_REPLY_BYTES)
        {
            reply = CallReply::Rejected;
        }
        self.directory.with(self.control, |owner| {
            if let CallReply::Read(value) | CallReply::Committed(value) = &mut reply
                && profile::has_projection(value)
            {
                owner.current_identity(self.session, self.control)?;
                if profile::project_profiles(value, Some(owner.active()?), None).is_err() {
                    reply = match reply {
                        CallReply::Committed(_) => CallReply::Unknown,
                        _ => CallReply::Rejected,
                    };
                }
            }
            owner.current_identity(self.session, self.control)?;
            send(reply)
        })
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
        prefix: ekdys_peer::account::session::CommandHeader,
        request: &[u8],
        conversation: &mut Conversation<'_, '_>,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        current()?;
        let mut response = Zeroizing::new(prefix.bytes().to_vec());
        match prefix.opcode() {
            protocol::OPEN => {
                let (package, background) = protocol::parse_open(request)?;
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
                let (package, id) = protocol::parse_session(request)?;
                let found = self.find(package, id);
                if prefix.opcode() == protocol::CLOSE
                    && let Some(index) = found
                {
                    self.leases.swap_remove(index);
                }
                response.push(u8::from(found.is_some()));
            }
            protocol::FOREGROUND => {
                let [value] = request else {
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
        mut caller: Caller<'_, '_>,
        request: &[u8],
        attachment: bool,
        application: Option<&mut PluginApplication<'_>>,
        send: impl FnOnce(CallReply) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let reply = match (
            protocol::parse_account_call(request, attachment),
            application,
        ) {
            (Ok((package, lease, value)), Some(route))
                if package == &route.package && self.find(package, lease).is_some() =>
            {
                route.invoke(&mut caller, value)?
            }
            (Err(_), _) => CallReply::Rejected,
            _ => CallReply::Denied,
        };
        caller.deliver(reply, attachment, send)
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
