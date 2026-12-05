//! Shared real mTLS current authority for account and mail ledger journeys.
use super::peer_pki::Pki;
use crate::current::Authority;
use ekdys_peer::{
    Control, Listener, Service,
    current::{Client, SCOPE},
};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(crate) fn serve_with<T>(
    authority: &mut Authority,
    pki: &Pki,
    operation: impl FnOnce(Client) -> T,
) -> T {
    serve_with_fault(authority, pki, false, operation)
}
pub(crate) fn serve_mailbox<T>(
    authority: &mut Authority,
    pki: &Pki,
    operation: impl FnOnce(Client) -> T,
) -> T {
    serve_mailbox_with_limit(authority, pki, 256, Duration::from_secs(30), operation)
}
pub(crate) fn serve_mailbox_with_limit<T>(
    authority: &mut Authority,
    pki: &Pki,
    accepted_limit: usize,
    lifetime: Duration,
    operation: impl FnOnce(Client) -> T,
) -> T {
    serve_with_limit(authority, pki, false, lifetime, accepted_limit, operation)
}
pub(crate) fn serve_with_fault<T>(
    authority: &mut Authority,
    pki: &Pki,
    lose_completion: bool,
    operation: impl FnOnce(Client) -> T,
) -> T {
    serve_for(
        authority,
        pki,
        lose_completion,
        ekdys_peer::EXCHANGE_TIMEOUT,
        operation,
    )
}
pub(crate) fn serve_for<T>(
    authority: &mut Authority,
    pki: &Pki,
    lose_completion: bool,
    lifetime: Duration,
    operation: impl FnOnce(Client) -> T,
) -> T {
    serve_with_limit(authority, pki, lose_completion, lifetime, 256, operation)
}

fn serve_with_limit<T>(
    authority: &mut Authority,
    pki: &Pki,
    lose_completion: bool,
    lifetime: Duration,
    accepted_limit: usize,
    operation: impl FnOnce(Client) -> T,
) -> T {
    let stop = AtomicBool::new(false);
    let network = Control::new(Instant::now(), &|| false);
    let listener = Listener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0), &network).unwrap();
    let client = Client::new(
        &pki.pair(0, 1, SCOPE),
        listener.local_addr().unwrap(),
        "peer.ekdys.test",
        &pki.pin(1),
    )
    .unwrap();
    let pair = pki.pair(1, 0, SCOPE);
    std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            let cancelled = || stop.load(Ordering::Acquire);
            let deadline = Instant::now() + lifetime;
            let mut service = if lifetime == ekdys_peer::EXCHANGE_TIMEOUT {
                Service::supervised(listener, pair, deadline, &cancelled)
            } else {
                Service::deployment(listener, pair, deadline, &cancelled, accepted_limit)
            }
            .unwrap();
            let mut lost = false;
            while !cancelled() {
                let mut respond = |raw: &[u8], control: &Control<'_>| {
                    let request = ekdys_peer::current::Request::parse(raw)?;
                    let response = authority.respond(raw, &|| control.check_release())?;
                    if lose_completion
                        && request.operation == ekdys_peer::current::Operation::Complete
                    {
                        lost = true;
                        return Err("synthetic_lost_receipt");
                    }
                    Ok(response)
                };
                let result = if lifetime == ekdys_peer::EXCHANGE_TIMEOUT {
                    let control = Control::new(Instant::now(), &cancelled);
                    service.respond(&control, |raw| respond(raw, &control))
                } else {
                    service.respond_next(ekdys_peer::current::MAX_BYTES, respond)
                };
                if cancelled() {
                    break;
                }
                if lost {
                    assert_eq!(result, Err("peer_exchange_unknown"));
                    break;
                }
                result.unwrap();
            }
            service.close().unwrap();
        });
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| operation(client)));
        stop.store(true, Ordering::Release);
        server.join().unwrap();
        result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}
