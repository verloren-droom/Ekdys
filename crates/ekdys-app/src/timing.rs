//! Content-free, cumulative timings measured by the trusted host.

use serde::Serialize;
use std::time::Duration;

/// Counts and totals can be differenced between snapshots. The maximum covers
/// the owning metric's lifetime, including observations before a load window.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Timing {
    pub count: u64,
    pub total_us: u64,
    pub max_us: u64,
}

impl Timing {
    /// Sub-microsecond durations still count as samples with zero microseconds.
    pub fn record(&mut self, duration: Duration) {
        let micros = duration.as_micros().min(u128::from(u64::MAX)) as u64;
        self.count = self.count.saturating_add(1);
        self.total_us = self.total_us.saturating_add(micros);
        self.max_us = self.max_us.max(micros);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_and_sub_microsecond_samples_are_counted_without_rounding_up() {
        let mut timing = Timing::default();
        timing.record(Duration::ZERO);
        timing.record(Duration::from_nanos(999));
        assert_eq!(
            timing,
            Timing {
                count: 2,
                total_us: 0,
                max_us: 0,
            }
        );
        timing.record(Duration::from_micros(7));
        timing.record(Duration::from_micros(3));
        assert_eq!(
            timing,
            Timing {
                count: 4,
                total_us: 10,
                max_us: 7,
            }
        );
    }

    #[test]
    fn duration_overflow_and_cumulative_counters_saturate_without_wrapping() {
        let mut timing = Timing {
            count: u64::MAX - 1,
            total_us: u64::MAX - 5,
            max_us: 3,
        };
        timing.record(Duration::from_micros(10));
        assert_eq!(
            timing,
            Timing {
                count: u64::MAX,
                total_us: u64::MAX,
                max_us: 10,
            }
        );
        timing.record(Duration::MAX);
        assert_eq!(
            timing,
            Timing {
                count: u64::MAX,
                total_us: u64::MAX,
                max_us: u64::MAX,
            }
        );
    }
}
