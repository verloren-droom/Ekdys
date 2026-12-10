use super::*;
use crate::test_support::peer_pki as pki;
use ekdys_core::events::{Access, Route};
use ekdys_peer::{
    Control, Listener,
    events::{self, SCOPE},
};

#[test]
fn server_and_tls_peer_share_original_request_floor_state_and_extension_owner() {
    let pki = pki::Pki::new();
    let mut engine = engine(true);
    let stopped = || false;
    let network = Control::new(Instant::now(), &stopped);
    let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &network).unwrap();
    let address = listener.local_addr().unwrap();
    let closed = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(10);
    let control = RequestControl::new(&closed, deadline, &shutdown, deadline);
    let request = |id, revision| input(id, revision, "synthetic");
    assert_eq!(
        engine
            .event_operation(
                "subject:1",
                &request(1, 1),
                Route::Peer,
                Access::ServerOnly,
                &control
            )
            .unwrap_err(),
        "event_route_forbidden"
    );
    assert_eq!(engine.request_floor("subject:1"), Ok(0));
    let result = engine
        .dispatch_connection("subject:1", 1, &request(1, 1), &control)
        .unwrap();
    let DispatchResult::Event(commit) = result else {
        panic!("wrong domain");
    };
    assert_eq!(commit.receipt()["code"], "memory_accepted");
    assert_eq!(
        engine
            .event_operation(
                "subject:1",
                &request(1, 2),
                Route::Peer,
                Access::ServerAndPeer,
                &control
            )
            .unwrap_err(),
        "request_repeated"
    );
    // Complete the first operation's extension before constructing the next
    // input. The extension legitimately advances the original revision.
    engine.settle_extensions(deadline, &stopped).unwrap();
    let revision = engine.revision();
    // A real authenticated peer reaches exactly that same Engine.
    let raw = request(2, revision);
    let result = std::thread::scope(|threads| {
        let server = threads.spawn(|| {
            let stopped = || false;
            let network = Control::new(Instant::now(), &stopped);
            let mut service = ekdys_peer::Service::new(listener, pki.pair(1, 0, SCOPE), &network);
            let result = events::respond(
                &mut service,
                Access::ServerAndPeer,
                &network,
                &|| Ok(()),
                |raw, access, current| {
                    engine.peer_event_operation("subject:1", raw, access, current)
                },
            );
            service.close().unwrap();
            result
        });
        let result =
            pki.pair(0, 1, SCOPE)
                .connect(address, "peer.ekdys.test", raw.as_bytes(), &network);
        server.join().unwrap().unwrap();
        serde_json::from_slice::<Value>(&result.unwrap()).unwrap()
    });
    assert_eq!(result["id"], 2);
    assert_eq!(result["revision"], revision + 1);
    assert_eq!(engine.request_floor("subject:1"), Ok(2));
    assert_eq!(
        engine
            .dispatch_connection("subject:1", 1, &raw, &control)
            .err(),
        Some("request_repeated")
    );
    let initial = engine.metrics().extension_committed;
    engine.settle_extensions(deadline, &stopped).unwrap();
    assert!(engine.metrics().extension_committed > initial);
}

#[test]
fn peer_event_refuses_other_domains_and_stale_current_before_commit_then_recovers() {
    use std::cell::Cell;
    let mut engine = engine(false);
    let closed = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(10);
    let current = Cell::new(0);
    let guard = || {
        let n = current.get() + 1;
        current.set(n);
        if n >= 2 {
            Err("account_session_revoked")
        } else {
            Ok(())
        }
    };
    let control = RequestControl::new(&closed, deadline, &shutdown, deadline).with_commit(&guard);
    let raw_input = input(1, 1, "not committed");
    assert_eq!(
        engine
            .event_operation(
                "subject:1",
                &raw_input,
                Route::Peer,
                Access::ServerAndPeer,
                &control
            )
            .err(),
        Some("account_session_revoked")
    );
    assert_eq!(engine.revision(), 1);
    assert_eq!(engine.request_floor("subject:1"), Ok(1));
    let control = RequestControl::new(&closed, deadline, &shutdown, deadline);
    for kind in ["data", "upload", "event", "manage"] {
        let raw=json!({"version":1,"kind":kind,"id":2,"revision":1,"inputRevision":1,"action":"append","value":"no"}).to_string();
        assert!(
            engine
                .event_operation(
                    "subject:1",
                    &raw,
                    Route::Peer,
                    Access::ServerAndPeer,
                    &control
                )
                .is_err()
        );
    }
    assert_eq!(engine.request_floor("subject:1"), Ok(1));
    assert_eq!(
        engine
            .event_operation(
                "subject:1",
                &input(2, 1, "recovered"),
                Route::Server,
                Access::ServerAndPeer,
                &control
            )
            .unwrap()["revision"],
        2
    );
}
