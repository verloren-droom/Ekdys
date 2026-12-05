//! Own the original clipboard operation across trusted human/OS consent.
use super::{Capability, Control, Host, Prepared, Request};
use ekdys_core::{Consent, ConsentRequest, HostError};
use ekdys_executor::CancellationSignal;
use std::time::{Duration, Instant};

const CONSENT_TIMEOUT: Duration = Duration::from_secs(60);
mod group;
pub use group::PendingGroup;

pub enum Access<'a> {
    Ready(Prepared<'a>),
    Pending(Pending<'a>),
}

/// No sensitive clipboard data is read or sent to the UI by this description.
/// Manifest strings are untrusted plain text and must be escaped when rendered.
pub struct ConsentDetails<'a> {
    pub plugin: &'a str,
    pub capability: Capability,
    pub purpose: &'a str,
    pub scope: &'a str,
    pub max_bytes: usize,
    pub deadline: Instant,
}

pub struct Pending<'a> {
    plugin: String,
    capability: Capability,
    request: Request,
    consent: ConsentRequest,
    control: Control<'a>,
}

/// Trusted assembly only: invoke after validating the original user action,
/// current plugin/subject/session and foreground state. Background/plugin wire
/// requests cannot themselves prove interactivity. Use Prepared::new without
/// trusted interaction; absence of a UI/OS approval must never become Allow.
pub fn request_on_use<'a>(
    host: &Host,
    plugin: &str,
    input: &str,
    parent_deadline: Instant,
    cancelled: &'a dyn CancellationSignal,
) -> Result<Access<'a>, &'static str> {
    let control = Control {
        deadline: parent_deadline.min(Instant::now() + CONSENT_TIMEOUT),
        cancelled,
    };
    control.check()?;
    let (request, capability) = Request::parse(input)?;
    match host.begin_call(plugin, capability) {
        Ok(ticket) => Ok(Access::Ready(Prepared {
            plugin: plugin.into(),
            ticket,
            capability,
            request,
            control: Control::new(control.deadline, cancelled),
        })),
        Err(HostError::PermissionDenied) => {
            let consent = host
                .request_once(plugin, capability, control.deadline)
                .map_err(|error| error.code())?;
            Ok(Access::Pending(Pending {
                plugin: plugin.into(),
                capability,
                request,
                consent,
                control,
            }))
        }
        Err(error) => Err(error.code()),
    }
}

impl<'a> Pending<'a> {
    pub fn details<'h>(&self, host: &'h Host) -> Result<ConsentDetails<'h>, &'static str> {
        self.control.check()?;
        let (plugin, permission) = host
            .inspect_consent(&self.consent)
            .map_err(|error| error.code())?;
        Ok(ConsentDetails {
            plugin,
            capability: permission.capability,
            purpose: &permission.purpose,
            scope: &permission.scope,
            max_bytes: self
                .request
                .max_bytes
                .unwrap_or_else(|| self.request.text.as_ref().map_or(0, |text| text.len())),
            deadline: self.control.deadline,
        })
    }

    /// Only after trusted UI selection AND any missing OS permission completed.
    /// The assembly must invalidate the original cancellation on account/user
    /// action/foreground changes. A late OS callback cannot revive this object.
    pub fn decide(self, host: &mut Host, consent: Consent) -> Result<Prepared<'a>, &'static str> {
        self.control.check()?;
        let control = Control::new(self.control.deadline, self.control.cancelled);
        let ticket = host
            .resolve_once(self.consent, consent, control.deadline)
            .map_err(|error| error.code())?;
        control.check()?;
        Ok(Prepared {
            plugin: self.plugin,
            ticket,
            capability: self.capability,
            request: self.request,
            control,
        })
    }
}
