//! Selected peer ingress borrows the original Engine and identity authority.
//! It cannot import grants or select storage/management from remote JSON.
use super::*;
use ekdys_peer::events::{Access, Route};
#[cfg(unix)]
use ekdys_peer::{Control, Service};
#[cfg(unix)]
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

    #[cfg(unix)]
    pub fn serve_peer_event(
        &mut self,
        service: &mut Service<'_>,
        subject: &str,
        access: Access,
        network: &Control<'_>,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        access.check(Route::Peer)?;
        current()?;
        if !service.has_scope(ekdys_peer::events::SCOPE) {
            return Err("peer_scope_mismatch");
        }
        let release = || {
            network.check_release()?;
            current()
        };
        let bounded = network.with_limit(16_384);
        service.respond(&bounded.with_release(&release), |request| {
            let raw = std::str::from_utf8(request).map_err(|_| "invalid_input")?;
            let closed = AtomicBool::new(false);
            let shutdown = AtomicBool::new(false);
            let deadline = Instant::now() + REQUEST_TIMEOUT;
            let guard = || {
                network.check()?;
                current()
            };
            let control =
                RequestControl::new(&closed, deadline, &shutdown, deadline).with_commit(&guard);
            let result = self.event_operation(subject, raw, Route::Peer, access, &control)?;
            control.check_commit().map_err(|_| "event_result_unknown")?;
            let bytes = serde_json::to_vec(&result).map_err(|_| "event_result_unknown")?;
            Ok(Zeroizing::new(bytes))
        })
    }
}
