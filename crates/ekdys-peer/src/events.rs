//! Explicit transport choice, never permission, discovery or automatic fallback.
use crate::{Control, Service};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Server,
    Peer,
}
#[derive(Clone, Copy)]
pub enum Access {
    ServerOnly,
    ServerAndPeer,
}
impl Access {
    pub fn check(self, route: Route) -> Result<(), &'static str> {
        if matches!((self, route), (Self::ServerOnly, Route::Peer)) {
            Err("event_route_forbidden")
        } else {
            Ok(())
        }
    }
}
pub const SCOPE: &str = "dev.ekdys.events";

/// Receive one event and release the resulting receipt only while the
/// independently selected authority and network control still permit it.
pub fn respond(
    service: &mut Service<'_>,
    access: Access,
    network: &Control<'_>,
    current: &dyn Fn() -> Result<(), &'static str>,
    operation: impl FnOnce(
        &str,
        Access,
        &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<serde_json::Value, &'static str>,
) -> Result<(), &'static str> {
    access.check(Route::Peer)?;
    current()?;
    if !service.has_scope(SCOPE) {
        return Err("peer_scope_mismatch");
    }
    let release = || {
        network.check_release()?;
        current()
    };
    let commit = || {
        network.check()?;
        current()
    };
    let bounded = network.with_limit(16_384);
    service.respond(&bounded.with_release(&release), |request| {
        let raw = std::str::from_utf8(request).map_err(|_| "invalid_input")?;
        let receipt = operation(raw, access, &commit)?;
        serde_json::to_vec(&receipt)
            .map(Zeroizing::new)
            .map_err(|_| "event_result_unknown")
    })
}
