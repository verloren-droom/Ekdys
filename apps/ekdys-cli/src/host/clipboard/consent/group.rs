//! Group the two distinct clipboard permissions without bundling their grants.
use super::{Consent, ConsentDetails, Control, Host, Pending, Prepared};

/// Trusted assembly only. Owns two original operations through one explicit
/// per-item selection; no defaults, native access, retries or copied payloads.
pub struct PendingGroup<'a> {
    operations: [Pending<'a>; 2],
}

impl<'a> PendingGroup<'a> {
    pub fn new(operations: [Pending<'a>; 2]) -> Result<Self, &'static str> {
        let [first, second] = &operations;
        if first.plugin != second.plugin || first.capability == second.capability {
            return Err("clipboard_request_invalid");
        }
        Ok(Self { operations })
    }

    /// Present each purpose, operation, scope and bound separately. A group is
    /// never evidence that either the user or the OS has approved any item.
    pub fn details<'h>(&self, host: &'h Host) -> Result<[ConsentDetails<'h>; 2], &'static str> {
        let details = [
            self.operations[0].details(host)?,
            self.operations[1].details(host)?,
        ];
        let deadline = details[0].deadline.min(details[1].deadline);
        Ok(details.map(|detail| ConsentDetails { deadline, ..detail }))
    }

    /// After trusted UI and OS approval, commit the exact per-item intersection.
    /// None denotes denial, not empty clipboard content or successful execution.
    /// Each returned Prepared must still be explicitly consumed by its owner.
    pub fn decide(
        self,
        host: &mut Host,
        selections: [Consent; 2],
    ) -> Result<[Option<Prepared<'a>>; 2], &'static str> {
        let [first, second] = self.operations;
        first.control.check()?;
        second.control.check()?;
        let deadline = Control::new(
            first.control.deadline.min(second.control.deadline),
            first.control.cancelled,
        )
        .deadline;
        let [first_ticket, second_ticket] = host
            .resolve_consents(
                [
                    (first.consent, selections[0]),
                    (second.consent, selections[1]),
                ],
                deadline,
            )
            .map_err(|error| error.code())?;
        first.control.check()?;
        second.control.check()?;
        Ok([
            (
                first_ticket,
                first.plugin,
                first.capability,
                first.request,
                first.control,
            ),
            (
                second_ticket,
                second.plugin,
                second.capability,
                second.request,
                second.control,
            ),
        ]
        .map(|(ticket, plugin, capability, request, control)| {
            ticket.map(|ticket| Prepared {
                plugin,
                ticket,
                capability,
                request,
                control: Control {
                    deadline,
                    cancelled: control.cancelled,
                },
            })
        }))
    }
}
