//! Event ingress choices shared by the Engine and transport adapters.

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
