//! Cancellation and completion of listeners sharing one account directory.
use super::finish_cleanup;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

type Outcome = Result<(), &'static str>;

#[derive(Default)]
pub(super) struct Listeners<'a> {
    stopped: AtomicBool,
    wake: Option<&'a (dyn Fn() -> Outcome + Sync)>,
}

impl<'a> Listeners<'a> {
    pub fn with_wakeup(wake: &'a (dyn Fn() -> Outcome + Sync)) -> Self {
        Self {
            wake: Some(wake),
            ..Self::default()
        }
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub fn stop(&self) -> Outcome {
        if !self.stopped.swap(true, Ordering::AcqRel)
            && let Some(wake) = self.wake
        {
            wake()?;
        }
        Ok(())
    }

    pub fn run(&self, serve: impl FnOnce() -> Outcome) -> Outcome {
        // A scope joins its children before propagating a panic. Signal siblings
        // from the failing stack, before any join can wait for an idle listener.
        struct StopOnPanic<'a>(&'a Listeners<'a>);
        impl Drop for StopOnPanic<'_> {
            fn drop(&mut self) {
                if thread::panicking() {
                    let _ = self.0.stop();
                }
            }
        }
        let _guard = StopOnPanic(self);
        let result = serve();
        if result.is_err() {
            return finish_cleanup(result, self.stop());
        }
        result
    }

    pub fn serve_pair(&self, serve: impl Fn() -> Outcome + Sync) -> Outcome {
        thread::scope(|scope| {
            let peer = thread::Builder::new()
                .name("account-peer".into())
                .spawn_scoped(scope, || self.run(&serve));
            let Ok(peer) = peer else {
                return finish_cleanup(Err("account_listener_spawn_failed"), self.stop());
            };
            let local = self.run(&serve);
            let remote = peer.join().unwrap_or(Err("account_listener_failed"));
            combine(local, remote)
        })
    }
}

pub(super) fn combine(first: Outcome, second: Outcome) -> Outcome {
    let (Err(a), Err(b)) = (first, second) else {
        return first.and(second);
    };
    if a.contains("cleanup_failed") || b.contains("cleanup_failed") {
        return Err(if a.contains("unknown") || b.contains("unknown") {
            "account_unknown_cleanup_failed"
        } else {
            "account_cleanup_failed"
        });
    }
    if b.contains("unknown") { second } else { first }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn only_fatal_results_wake_siblings_and_cleanup_preserves_unknown() {
        let wakes = AtomicUsize::new(0);
        let wake = || {
            wakes.fetch_add(1, Ordering::Relaxed);
            Err("account_cleanup_failed")
        };
        let listeners = Listeners::with_wakeup(&wake);
        listeners.serve_pair(|| Ok(())).unwrap();
        assert!(!listeners.stopped());
        let result = listeners.serve_pair(|| Err("user_activation_unknown"));
        assert_eq!(result, Err("account_unknown_cleanup_failed"));
        assert!(listeners.stopped());
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert_eq!(combine(Err("account_listener_failed"), result), result);
        assert_eq!(combine(result, Err("account_listener_failed")), result);
    }
}
