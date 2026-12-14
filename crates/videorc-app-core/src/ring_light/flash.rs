//! At most three on/off changes in any one second (the WCAG 2.3.1
//! three-flashes line), so a held shortcut or a fast clicker cannot strobe a
//! light that fills the edges of a screen.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const MAX_CHANGES: usize = 3;
pub const WINDOW: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Default)]
pub struct FlashLimiter {
    changes: VecDeque<Instant>,
}

impl FlashLimiter {
    /// Whether a change at `now` may happen; an allowed change is counted.
    pub fn allow(&mut self, now: Instant) -> bool {
        while let Some(oldest) = self.changes.front() {
            if now.saturating_duration_since(*oldest) >= WINDOW {
                self.changes.pop_front();
            } else {
                break;
            }
        }
        if self.changes.len() >= MAX_CHANGES {
            return false;
        }
        self.changes.push_back(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fourth_change_in_one_second_is_dropped() {
        let start = Instant::now();
        let mut limiter = FlashLimiter::default();
        assert!(limiter.allow(start));
        assert!(limiter.allow(start + Duration::from_millis(100)));
        assert!(limiter.allow(start + Duration::from_millis(200)));
        assert!(!limiter.allow(start + Duration::from_millis(300)));
        assert!(
            !limiter.allow(start + Duration::from_millis(999)),
            "still inside the first change's second"
        );
        assert!(
            limiter.allow(start + Duration::from_millis(1000)),
            "the first change has left the window"
        );
        assert!(!limiter.allow(start + Duration::from_millis(1050)));
        assert!(limiter.allow(start + Duration::from_millis(1100)));
    }

    #[test]
    fn a_dropped_change_is_not_counted() {
        let start = Instant::now();
        let mut limiter = FlashLimiter::default();
        for step in 0..3 {
            assert!(limiter.allow(start + Duration::from_millis(step)));
        }
        for step in 3..50 {
            assert!(!limiter.allow(start + Duration::from_millis(step)));
        }
        // Dropped changes never pushed the window on.
        assert!(limiter.allow(start + Duration::from_millis(1000)));
    }
}
