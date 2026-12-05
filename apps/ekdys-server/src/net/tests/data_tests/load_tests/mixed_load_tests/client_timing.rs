//! Optional bounded diagnostics; never subtract CPU from acceptance latency.

use super::*;

#[derive(Clone, Copy)]
pub(super) struct Point {
    wall: Instant,
    cpu: Duration,
}

impl Point {
    pub(super) fn now(enabled: bool) -> Option<Self> {
        if !enabled {
            return None;
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let cpu = nix::time::clock_gettime(nix::time::ClockId::CLOCK_THREAD_CPUTIME_ID)
                .expect("client diagnostic thread CPU clock unavailable");
            Some(Self {
                wall: Instant::now(),
                cpu: Duration::new(
                    cpu.tv_sec().try_into().unwrap(),
                    cpu.tv_nsec().try_into().unwrap(),
                ),
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            panic!("client diagnostic CPU clock unsupported on this target");
        }
    }

    pub(super) fn elapsed(self, end: Self) -> Span {
        Span {
            wall_us: micros(end.wall.duration_since(self.wall)),
            cpu_us: micros(
                end.cpu
                    .checked_sub(self.cpu)
                    .expect("thread CPU clock reversed"),
            ),
        }
    }
}

#[derive(Clone, Copy, serde::Serialize)]
pub(super) struct Span {
    wall_us: u64,
    cpu_us: u64,
}

#[derive(Clone, Copy, serde::Serialize)]
pub(super) struct Wait {
    pub entered_us: u64,
    pub deadline_us: u64,
    pub returned_us: u64,
    pub elapsed: Span,
}

#[derive(Clone, Copy, serde::Serialize)]
pub(super) struct Timing {
    pub preceding_wait: Option<Wait>,
    pub loop_to_build: Span,
    pub build: Span,
    pub serialize: Span,
}
