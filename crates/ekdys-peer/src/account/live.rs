//! Independent lifetime for an admitted, connection-bound ordinary session.
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

pub const SCOPE: &str = "dev.ekdys.account-live";
pub const MAX_COMMANDS: u8 = 128;
pub const HEARTBEAT: Duration = Duration::from_secs(25);
pub const LIFETIME: Duration = Duration::from_secs(900);
pub const STEP: Duration = Duration::from_secs(15);

pub struct Lifetime {
    end: Cell<Instant>,
    phase: Cell<Instant>,
}

impl Lifetime {
    pub fn new(started: Instant) -> Self {
        Self {
            end: Cell::new(started + LIFETIME),
            phase: Cell::new(started + STEP),
        }
    }

    pub fn end(&self) -> Instant {
        self.end.get()
    }

    pub fn deadline(&self) -> Instant {
        self.phase.get().min(self.end())
    }

    pub fn cap(&self, deadline: Instant) {
        self.end.set(self.end().min(deadline));
    }

    pub fn wait(&self) {
        self.phase.set(self.end());
    }

    pub(crate) fn waiting(&self) -> bool {
        self.phase.get() == self.end()
    }

    pub fn step(&self) {
        self.phase.set(Instant::now() + STEP);
    }
}
