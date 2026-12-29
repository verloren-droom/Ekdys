//! Independent lifetime for an admitted, connection-bound ordinary session.
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

pub const ALPN: &[u8] = b"ekdys-account-live/1";
pub const SCOPE: &str = "dev.ekdys.account-live";
pub const HEARTBEAT: Duration = Duration::from_secs(25);
pub const LIFETIME: Duration = Duration::from_secs(900);
pub const STEP: Duration = Duration::from_secs(15);

pub struct Lifetime {
    end: Cell<Instant>,
    command_deadline: Cell<Option<Instant>>,
}

impl Lifetime {
    pub fn new(started: Instant) -> Self {
        Self {
            end: Cell::new(started + LIFETIME),
            command_deadline: Cell::new(Some(started + STEP)),
        }
    }

    pub fn end(&self) -> Instant {
        self.end.get()
    }

    pub fn deadline(&self) -> Instant {
        self.command_deadline
            .get()
            .map_or(self.end(), |step| step.min(self.end()))
    }

    pub fn cap(&self, deadline: Instant) {
        self.end.set(self.end().min(deadline));
    }

    pub fn wait(&self) {
        self.command_deadline.set(None);
    }

    #[cfg(unix)]
    pub(crate) fn waiting(&self) -> bool {
        self.command_deadline.get().is_none()
    }

    pub fn step(&self) {
        self.command_deadline.set(Some(Instant::now() + STEP));
    }

    /// Policy checks and handoff to the connection owner consume the first step.
    pub(crate) fn accepted(&self, started: Instant) {
        self.command_deadline
            .set(Some(self.deadline().min(started + STEP)));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn tighter_caps_keep_idle_and_active_sessions_independent() {
        let started = Instant::now();
        let idle = Lifetime::new(started);
        let active = Lifetime::new(started);
        idle.wait();
        for round in 1..=512 {
            let end = started + LIFETIME - Duration::from_secs(round);
            idle.cap(end);
            assert!(idle.waiting());
            assert_eq!(idle.deadline(), end);
            active.step();
            assert!(!active.waiting());
            assert_eq!(active.end(), started + LIFETIME);
        }
        let same = Lifetime::new(started);
        same.cap(started + STEP);
        assert!(!same.waiting());
        idle.step();
        idle.wait();
        idle.cap(started + LIFETIME);
        assert_eq!(
            idle.deadline(),
            started + LIFETIME - Duration::from_secs(512)
        );
    }
}
