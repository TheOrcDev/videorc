//! When a take on the Windows graphics chip may restart its chip session.
//!
//! The monitor makes the restart, and each encoder writer decides whether to
//! wait for it. They notice one failure at different moments, so they ask one
//! shared ledger, and the first answer about a failed generation is the answer
//! for everyone. With a rule each, one could give up while another restarts.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A restart that ran this long without a failure gives the right to another.
pub(crate) const GOOD_FOR: Duration = Duration::from_secs(60);
/// A broken driver must end a take at some point, not stutter for ever.
pub(crate) const RESTARTS_PER_TAKE: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartRefusal {
    /// The session failed again too soon after its last restart.
    FailedAgain,
    /// The take has used all its restarts.
    TooMany,
    /// A restart was tried and did not work.
    RestartFailed,
}

impl std::fmt::Display for RestartRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FailedAgain => write!(
                formatter,
                "it failed again within {} seconds of its last restart",
                GOOD_FOR.as_secs()
            ),
            Self::TooMany => write!(
                formatter,
                "it already restarted {RESTARTS_PER_TAKE} times in this take"
            ),
            Self::RestartFailed => formatter.write_str("its restart did not work"),
        }
    }
}

#[derive(Debug, Default)]
struct Ledger {
    restarts: u8,
    running_since: Option<Instant>,
    /// The newest failed generation and what was decided about it.
    decided: Option<(u64, Result<(), RestartRefusal>)>,
}

/// One per take, shared by its monitor and its writers.
#[derive(Debug, Clone, Default)]
pub(crate) struct RestartLedger(Arc<Mutex<Ledger>>);

impl RestartLedger {
    /// `generation` failed: may it be restarted?
    pub(crate) fn may_restart(&self, generation: u64, now: Instant) -> Result<(), RestartRefusal> {
        let mut ledger = self.lock();
        if let Some((decided, answer)) = ledger.decided
            && decided == generation
        {
            return answer;
        }
        let answer = if ledger.restarts >= RESTARTS_PER_TAKE {
            Err(RestartRefusal::TooMany)
        } else if ledger
            .running_since
            .is_some_and(|since| now.saturating_duration_since(since) < GOOD_FOR)
        {
            Err(RestartRefusal::FailedAgain)
        } else {
            Ok(())
        };
        ledger.decided = Some((generation, answer));
        answer
    }

    /// The restart of `failed_generation` works: its successor draws now.
    pub(crate) fn restarted(&self, failed_generation: u64, now: Instant) {
        let mut ledger = self.lock();
        debug_assert_eq!(ledger.decided, Some((failed_generation, Ok(()))));
        ledger.restarts = ledger.restarts.saturating_add(1);
        ledger.running_since = Some(now);
    }

    /// The restart of `failed_generation` did not work. Whoever still waits
    /// for it can stop waiting.
    pub(crate) fn restart_failed(&self, failed_generation: u64) {
        self.lock().decided = Some((failed_generation, Err(RestartRefusal::RestartFailed)));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Ledger> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn the_first_failure_may_restart_whenever_it_comes() {
        let start = Instant::now();
        assert_eq!(RestartLedger::default().may_restart(7, start), Ok(()));
        let hours_later = start + 3 * 3600 * SECOND;
        assert_eq!(RestartLedger::default().may_restart(7, hours_later), Ok(()));
    }

    #[test]
    fn another_restart_needs_sixty_good_seconds() {
        let start = Instant::now();
        for (ran, answer) in [
            (Duration::ZERO, Err(RestartRefusal::FailedAgain)),
            (
                GOOD_FOR - Duration::from_millis(1),
                Err(RestartRefusal::FailedAgain),
            ),
            (GOOD_FOR, Ok(())),
        ] {
            let ledger = RestartLedger::default();
            assert_eq!(ledger.may_restart(7, start), Ok(()));
            ledger.restarted(7, start);
            assert_eq!(ledger.may_restart(8, start + ran), answer, "{ran:?}");
        }
    }

    #[test]
    fn a_take_restarts_five_times_and_no_more() {
        let ledger = RestartLedger::default();
        let mut now = Instant::now();
        for generation in 1..=u64::from(RESTARTS_PER_TAKE) {
            assert_eq!(ledger.may_restart(generation, now), Ok(()));
            ledger.restarted(generation, now);
            now += 10 * GOOD_FOR;
        }
        assert_eq!(
            ledger.may_restart(6, now),
            Err(RestartRefusal::TooMany),
            "however well the last one ran"
        );
    }

    #[test]
    fn the_monitor_and_the_writers_get_one_answer_about_one_failure() {
        let start = Instant::now();
        let monitor = RestartLedger::default();
        let writer = monitor.clone();
        assert_eq!(monitor.may_restart(7, start), Ok(()));
        monitor.restarted(7, start);
        // The writer notices just before the sixty seconds, the monitor after.
        let refused = Err(RestartRefusal::FailedAgain);
        let early = start + GOOD_FOR - Duration::from_millis(1);
        assert_eq!(writer.may_restart(8, early), refused);
        assert_eq!(monitor.may_restart(8, start + GOOD_FOR), refused);
        // And one that was allowed stays allowed while its restart takes time.
        let other = RestartLedger::default();
        assert_eq!(other.may_restart(1, start), Ok(()));
        assert_eq!(other.may_restart(1, start + 5 * SECOND), Ok(()));
    }

    #[test]
    fn nobody_waits_for_a_restart_that_did_not_work() {
        let start = Instant::now();
        let monitor = RestartLedger::default();
        let writer = monitor.clone();
        assert_eq!(writer.may_restart(7, start), Ok(()));
        monitor.restart_failed(7);
        assert_eq!(
            writer.may_restart(7, start + SECOND),
            Err(RestartRefusal::RestartFailed)
        );
    }
}
