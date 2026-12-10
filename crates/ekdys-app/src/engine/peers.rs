//! Selected peer ingress borrows the original Engine and identity authority.
//! It cannot import grants or select storage/management from remote JSON.
use super::*;
use ekdys_peer::events::{Access, Route};
use std::sync::atomic::AtomicBool;

impl Engine {
    /// One common input operation. The caller owns the endpoint, authenticated
    /// stable subject, explicit local access and current account observation.
    pub fn event_operation(
        &mut self,
        subject: &str,
        raw: &str,
        route: Route,
        access: Access,
        control: &RequestControl<'_>,
    ) -> Result<Value, &'static str> {
        access.check(route)?;
        control.check_commit()?;
        let index = self.subject_index(subject)?;
        let parsed = ParsedRequest::parse(raw);
        if !parsed.is_input() {
            return Err("event_route_operation_invalid");
        }
        // Reuse the original dispatcher and its sole request-floor/state owner.
        let result = self.dispatch_parsed_inner(subject, index, None, parsed, Some(control));
        self.record_dispatch_result(&result);
        let result = result?;
        let DispatchResult::Event(commit) = result else {
            return Err("event_route_operation_invalid");
        };
        control.check_commit().map_err(|_| "event_result_unknown")?;
        Ok(commit.receipt())
    }

    /// The selected ingress owns its connection and supplies the original
    /// currentness check. The Engine only owns the event budget and commit.
    pub fn peer_event_operation(
        &mut self,
        subject: &str,
        raw: &str,
        access: Access,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let closed = AtomicBool::new(false);
        let shutdown = AtomicBool::new(false);
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        let control =
            RequestControl::new(&closed, deadline, &shutdown, deadline).with_commit(current);
        let result = self.event_operation(subject, raw, Route::Peer, access, &control)?;
        control.check_commit().map_err(|_| "event_result_unknown")?;
        Ok(result)
    }
}
