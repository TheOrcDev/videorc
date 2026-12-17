//! The restart policy (`index.ts`, F-014 supervisor): a dead backend used to
//! leave the app a zombie that still reported Ready with a clickable Record
//! button. Restart with backoff; after too many crashes inside the window,
//! stop and say so. Never lie.
//!
//! Pure, so it is unit-tested with a fake clock.

use std::time::{Duration, Instant};

/// `BACKEND_RESTART_BACKOFF_MS`: one delay per attempt; the sixth crash in
/// the window exhausts the budget.
pub const RESTART_BACKOFF: [Duration; 5] = [
    Duration::from_millis(500),
    Duration::from_millis(1_000),
    Duration::from_millis(2_000),
    Duration::from_millis(4_000),
    Duration::from_millis(8_000),
];
/// `BACKEND_RESTART_WINDOW_MS`: crashes older than this no longer count,
/// unless no backend has said READY since (B10: see [`RestartPolicy`]).
pub const RESTART_WINDOW: Duration = Duration::from_secs(5 * 60);
/// `BACKEND_STABLE_UPTIME_MS`: a generation that ran this long after READY
/// forgives every earlier crash (sleep/wake storms must not permanently
/// exhaust the budget).
pub const STABLE_UPTIME: Duration = Duration::from_secs(60);

/// What to do after an unexpected exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartDecision {
    /// Start generation `attempt` of the ladder after `delay`.
    Restart { attempt: u32, delay: Duration },
    /// The budget is spent: stop restarting and say so.
    GiveUp { attempt: u32 },
}

impl RestartDecision {
    pub fn attempt(&self) -> u32 {
        match self {
            RestartDecision::Restart { attempt, .. } | RestartDecision::GiveUp { attempt } => {
                *attempt
            }
        }
    }
}

/// B10 review: uptime counts from READY, never from the spawn, and a crash
/// with no READY since it never ages out of the window. Before, a start
/// ended at the 90 s READY limit had run past [`STABLE_UPTIME`] since its
/// spawn and forgave every earlier crash, so a backend that always hangs
/// restarted forever as attempt 1. Counting from READY alone is not enough:
/// hung starts about 90 s apart would still age out of the 5 min window and
/// hold the ladder at attempt 4 forever.
#[derive(Debug, Default)]
pub struct RestartPolicy {
    crash_timestamps: Vec<Instant>,
    /// When the current generation said READY; `None` while it starts.
    ready_at: Option<Instant>,
    /// When any generation last said READY.
    last_ready: Option<Instant>,
}

impl RestartPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    /// A generation was spawned at `at`: it is not ready yet, so it has
    /// no uptime that could forgive a crash.
    pub fn started(&mut self, _at: Instant) {
        self.ready_at = None;
    }

    /// The current generation said READY at `at` (`backendLastStartAt`).
    pub fn ready(&mut self, at: Instant) {
        self.ready_at = Some(at);
        self.last_ready = Some(at);
    }

    /// An unexpected exit at `now`: `scheduleBackendRestart`. A start that
    /// never said READY is a crash like any other.
    pub fn on_crash(&mut self, now: Instant) -> RestartDecision {
        if let Some(ready) = self.ready_at
            && now.saturating_duration_since(ready) >= STABLE_UPTIME
        {
            self.crash_timestamps.clear();
        }
        let last_ready = self.last_ready;
        self.crash_timestamps.retain(|at| {
            now.saturating_duration_since(*at) < RESTART_WINDOW
                || last_ready.is_none_or(|ready| *at > ready)
        });
        self.ready_at = None;
        self.crash_timestamps.push(now);
        let attempt = self.crash_timestamps.len() as u32;
        match RESTART_BACKOFF.get(attempt as usize - 1) {
            Some(delay) => RestartDecision::Restart {
                attempt,
                delay: *delay,
            },
            None => RestartDecision::GiveUp { attempt },
        }
    }

    pub fn ladder_len() -> u32 {
        RESTART_BACKOFF.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_restarts_then_give_up() {
        let mut policy = RestartPolicy::new();
        let t0 = Instant::now();
        for (index, delay) in RESTART_BACKOFF.iter().enumerate() {
            let now = t0 + Duration::from_secs(index as u64);
            policy.started(now);
            policy.ready(now);
            assert_eq!(
                policy.on_crash(now + Duration::from_millis(100)),
                RestartDecision::Restart {
                    attempt: index as u32 + 1,
                    delay: *delay
                }
            );
        }
        let now = t0 + Duration::from_secs(10);
        policy.started(now);
        assert_eq!(
            policy.on_crash(now + Duration::from_millis(100)),
            RestartDecision::GiveUp { attempt: 6 }
        );
    }

    #[test]
    fn a_stable_minute_forgives_earlier_crashes() {
        let mut policy = RestartPolicy::new();
        let t0 = Instant::now();
        policy.started(t0);
        policy.ready(t0);
        assert_eq!(policy.on_crash(t0 + Duration::from_secs(1)).attempt(), 1);
        policy.started(t0 + Duration::from_secs(2));
        policy.ready(t0 + Duration::from_secs(2));
        assert_eq!(policy.on_crash(t0 + Duration::from_secs(3)).attempt(), 2);
        // The third generation runs for a minute after READY before dying.
        policy.started(t0 + Duration::from_secs(4));
        policy.ready(t0 + Duration::from_secs(4));
        assert_eq!(policy.on_crash(t0 + Duration::from_secs(64)).attempt(), 1);
    }

    #[test]
    fn crashes_outside_the_window_fall_off() {
        let mut policy = RestartPolicy::new();
        let t0 = Instant::now();
        policy.started(t0);
        policy.ready(t0);
        assert_eq!(policy.on_crash(t0 + Duration::from_secs(1)).attempt(), 1);
        // A generation six minutes later said READY and died at once: the
        // first crash is gone.
        let later = t0 + RESTART_WINDOW + Duration::from_secs(60);
        policy.started(later);
        policy.ready(later);
        assert_eq!(policy.on_crash(later + Duration::from_secs(1)).attempt(), 1);
    }

    /// Hung starts, each ended at the 90 s stall limit after its backoff.
    fn hung_starts(
        policy: &mut RestartPolicy,
        from: Instant,
        count: usize,
    ) -> Vec<RestartDecision> {
        let mut now = from;
        let mut decisions = Vec::new();
        for _ in 0..count {
            policy.started(now);
            now += Duration::from_secs(90);
            let decision = policy.on_crash(now);
            decisions.push(decision);
            if let RestartDecision::Restart { delay, .. } = decision {
                now += delay;
            }
        }
        decisions
    }

    #[test]
    fn repeated_failed_starts_exhaust_the_budget() {
        // B10 review: each failed start ran 90 s since its spawn, which used
        // to count as a stable minute and came back as attempt 1 forever.
        // They span about nine minutes, past the 5 min window, and still
        // add up.
        let mut policy = RestartPolicy::new();
        let decisions = hung_starts(&mut policy, Instant::now(), 6);
        let attempts: Vec<u32> = decisions.iter().map(RestartDecision::attempt).collect();
        assert_eq!(attempts, vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(decisions[5], RestartDecision::GiveUp { attempt: 6 });
    }

    #[test]
    fn failed_starts_after_a_ready_run_count_from_its_crash() {
        let mut policy = RestartPolicy::new();
        let t0 = Instant::now();
        // A generation runs for ten minutes after READY, then crashes.
        policy.started(t0);
        policy.ready(t0 + Duration::from_secs(2));
        let crash = t0 + Duration::from_secs(600);
        assert_eq!(policy.on_crash(crash).attempt(), 1);
        // Every start after it hangs: they add up from that crash.
        let decisions = hung_starts(&mut policy, crash + Duration::from_millis(500), 5);
        let attempts: Vec<u32> = decisions.iter().map(RestartDecision::attempt).collect();
        assert_eq!(attempts, vec![2, 3, 4, 5, 6]);

        // A start that says READY again lets the window age a failed start
        // out.
        let mut policy = RestartPolicy::new();
        policy.started(t0);
        assert_eq!(policy.on_crash(t0 + Duration::from_secs(90)).attempt(), 1);
        let later = t0 + Duration::from_secs(3_600);
        policy.started(later);
        policy.ready(later);
        assert_eq!(policy.on_crash(later + Duration::from_secs(1)).attempt(), 1);
    }
}
