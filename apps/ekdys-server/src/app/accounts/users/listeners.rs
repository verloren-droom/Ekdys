//! Cancellation and completion of listeners sharing one account directory.
use super::{finish_cleanup, text};
use ekdys_peer::{Control, Listener, PasswordConnection, PasswordServer, account::live};
use ekdys_server::connections::{self, Limits, RateLimit, Rejected};
use std::{
    ffi::OsString,
    os::fd::BorrowedFd,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};

type Outcome = Result<(), &'static str>;

pub(super) fn limits(args: &[OsString]) -> Result<(Option<Limits>, &[OsString]), &'static str> {
    if !args
        .first()
        .is_some_and(|flag| flag == "--connection-limits")
    {
        return Ok((None, args));
    }
    let [_, workers, rate, rest @ ..] = args else {
        return Err("account_input_invalid");
    };
    let parse = |value: &OsString| {
        let raw = text(value)?;
        raw.parse::<std::num::NonZeroU32>()
            .ok()
            .filter(|number| number.to_string() == raw)
            .ok_or("account_input_invalid")
    };
    Ok((
        Some(Limits {
            workers: parse(workers)?,
            accepts_per_second: parse(rate)?,
        }),
        rest,
    ))
}

pub(super) struct Login<'a> {
    pub listener: &'a Listener,
    pub transport: &'a PasswordServer,
    pub limits: Limits,
    pub deadline: Instant,
    pub stopped: &'a (dyn Fn() -> bool + Sync),
    pub supervisor: Option<BorrowedFd<'a>>,
}

impl Login<'_> {
    fn control<'a>(&'a self, lifetime: &'a live::Lifetime) -> Control<'a> {
        lifetime.cap(self.deadline);
        let control = Control::for_live(lifetime, self.stopped);
        match self.supervisor {
            Some(fd) => control.with_idle_wakeup(fd),
            None => control,
        }
    }

    fn accept(&self) -> Result<PasswordConnection, &'static str> {
        let lifetime = live::Lifetime::new(Instant::now());
        lifetime.wait();
        self.transport
            .accept(self.listener, &self.control(&lifetime))
    }
}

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

    pub fn serve_logins(
        &self,
        login: Login<'_>,
        serve: impl Fn(PasswordConnection, &Control<'_>) -> Outcome + Sync,
    ) -> Outcome {
        let errors = Mutex::new(Ok(()));
        let record = |result: Outcome| {
            if result.is_err() {
                let mut previous = errors.lock().unwrap();
                *previous = combine(*previous, result);
            }
        };
        let result = connections::run(
            login.limits.workers,
            |connection: PasswordConnection| {
                if (login.stopped)() || Instant::now() >= login.deadline {
                    return;
                }
                let lifetime = live::Lifetime::new(connection.accepted_at());
                let network = login.control(&lifetime);
                record(self.run(|| serve(connection, &network)));
            },
            || record(self.stop()),
            |submit| {
                let mut rate = RateLimit::new(login.limits.accepts_per_second);
                while !(login.stopped)() && Instant::now() < login.deadline {
                    let connection = match login.accept() {
                        Ok(connection) => connection,
                        Err("peer_cancelled") if (login.stopped)() => break,
                        Err("peer_deadline_exceeded") if Instant::now() >= login.deadline => break,
                        Err(error) => return Err(error),
                    };
                    if !rate.allow(connection.accepted_at()) {
                        continue;
                    }
                    match submit(connection) {
                        Ok(()) | Err(Rejected::Full) => (),
                        Err(Rejected::Stopped) => break,
                        Err(Rejected::Spawn) => return Err("account_listener_spawn_failed"),
                    }
                }
                Ok(())
            },
        );
        combine(
            result.unwrap_or(Err("account_listener_failed")),
            errors.into_inner().unwrap(),
        )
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
    fn connection_options_consume_only_complete_canonical_budgets() {
        let args = |line: &str| {
            line.split_whitespace()
                .map(OsString::from)
                .collect::<Vec<_>>()
        };
        let tail = args("--publish-services");
        assert_eq!(limits(&tail), Ok((None, tail.as_slice())));
        let supplied = args("--connection-limits 4294967295 357 --publish-services");
        let (config, rest) = limits(&supplied).unwrap();
        let config = config.unwrap();
        assert_eq!(config.workers.get(), u32::MAX);
        assert_eq!(config.accepts_per_second.get(), 357);
        assert_eq!(rest, tail);
        for invalid in [
            "",
            "1",
            "1 0",
            "0 1",
            "-2 4",
            "1 04",
            "2 +1",
            "4294967296 2",
        ] {
            let arguments = args(&format!("--connection-limits {invalid}"));
            assert_eq!(
                limits(&arguments),
                Err("account_input_invalid"),
                "{invalid}"
            );
        }
    }

    #[test]
    fn only_fatal_results_wake_siblings_and_cleanup_preserves_unknown() {
        let wakes = AtomicUsize::new(0);
        let wake = || {
            wakes.fetch_add(1, Ordering::Relaxed);
            Err("account_cleanup_failed")
        };
        let listeners = Listeners::with_wakeup(&wake);
        listeners.run(|| Ok(())).unwrap();
        assert!(!listeners.stopped());
        let result = listeners.run(|| Err("user_activation_unknown"));
        assert_eq!(result, Err("account_unknown_cleanup_failed"));
        assert!(listeners.stopped());
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert_eq!(combine(Err("account_listener_failed"), result), result);
        assert_eq!(combine(result, Err("account_listener_failed")), result);
    }
}
