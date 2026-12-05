use serde::Serialize;
use std::{cell::Cell, time::Instant};

/// Counts successful TCP payload transfers underneath TLS for one local caller.
pub struct Traffic {
    started: Cell<Instant>,
    uploaded: Cell<u64>,
    downloaded: Cell<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrafficSample {
    pub uploaded: u64,
    pub downloaded: u64,
    pub elapsed_micros: u64,
}

impl Default for Traffic {
    fn default() -> Self {
        Self {
            started: Cell::new(Instant::now()),
            uploaded: Cell::new(0),
            downloaded: Cell::new(0),
        }
    }
}

impl Traffic {
    pub(crate) fn transferred(&self, writing: bool, bytes: usize) {
        let count = if writing {
            &self.uploaded
        } else {
            &self.downloaded
        };
        count.set(count.get().saturating_add(bytes as u64));
    }

    pub fn take_sample(&self) -> TrafficSample {
        TrafficSample {
            uploaded: self.uploaded.replace(0),
            downloaded: self.downloaded.replace(0),
            elapsed_micros: self
                .started
                .replace(Instant::now())
                .elapsed()
                .as_micros()
                .max(1) as u64,
        }
    }

    pub fn restart(&self) {
        self.started.set(Instant::now());
        self.uploaded.set(0);
        self.downloaded.set(0);
    }
}
