//! Independent request cancellation, shutdown and expiry never confer authority.
use super::*;

#[test]
fn control_lifetime_observes_shutdown_and_expiry_without_poisoning_another_request() {
    let action = || ControlAction::Command("status".into());
    let shutdown = AtomicBool::new(false);
    let (cancelled, reply) = Control::new(action(), Instant::now() + CONTROL_REPLY_TIMEOUT);
    let (waiting, _wait) = Control::new(action(), Instant::now() + CONTROL_REPLY_TIMEOUT);
    reply.cancel();
    assert!(cancelled.operation.should_stop(&shutdown));
    assert!(!waiting.operation.should_stop(&shutdown));
    shutdown.store(true, Ordering::Release);
    assert!(waiting.operation.should_stop(&shutdown));
    assert!(!waiting.is_cancelled());
    let (expired, _wait) = Control::new(action(), Instant::now());
    assert!(expired.operation.should_stop(&AtomicBool::new(false)));
    assert!(!expired.is_cancelled());
    let (recovered, _wait) = Control::new(action(), Instant::now() + CONTROL_REPLY_TIMEOUT);
    assert!(!recovered.operation.should_stop(&AtomicBool::new(false)));
    assert!(waiting.operation.should_stop(&shutdown));
}
