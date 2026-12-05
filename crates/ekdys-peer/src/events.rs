//! Explicit transport choice, never permission, discovery or automatic fallback.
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
