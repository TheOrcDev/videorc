//! How long a command has really been working: its age without the time it
//! waited for the database.
//!
//! Every save goes through one database connection behind one lock. On a slow
//! disk a small command (a marker, a title, a setting) waits there for its
//! whole execution limit, and so does every command behind the same lock.
//! That looked like a wedged engine: it recycled itself, which ended the
//! running recording (signed 0.40.3, Windows, 2026-12-27, a marker during
//! Windows Update). The recycle can't help there, because ending the
//! recording needs the same database on the same disk.
//!
//! So the limit's clock stands still while the database is busy. A command
//! that is wedged anywhere else meets the same limit as before.

use std::sync::{Arc, LazyLock, Mutex, TryLockError};
use std::time::{Duration, Instant};

use crate::state::AppState;

/// How much waiting for the database one command is forgiven while nothing is
/// captured. A database that never comes back (a deadlock) still recycles the
/// engine then. While a capture runs there is no bound: see the module.
const IDLE_DATABASE_WAIT: Duration = Duration::from_secs(60);

/// The shortest pause between two looks at a command that is over its limit
/// only because of the database.
const COMMAND_CLOCK_RECHECK: Duration = Duration::from_millis(50);
/// The longest one. A command may have minutes (an MP4 export), and each look
/// says whether something was captured in the time since the last.
const COMMAND_CLOCK_LOOK: Duration = Duration::from_secs(10);

/// How long to wait before the next look at a command with `left` to go.
pub(crate) fn next_look(left: Duration) -> Duration {
    left.clamp(COMMAND_CLOCK_RECHECK, COMMAND_CLOCK_LOOK)
}

/// How long, in total, somebody held or waited for the database or the
/// secrets file: wall time during which there was at least one, never the sum
/// of theirs. Ten waiters for one second are one second.
#[derive(Debug, Default)]
pub(crate) struct BusyClock {
    inner: Mutex<BusyInner>,
}

#[derive(Debug, Default)]
struct BusyInner {
    users: usize,
    since: Option<Instant>,
    total: Duration,
}

impl BusyClock {
    /// The one of this process: the real database and the secrets file.
    pub(crate) fn of_process() -> &'static Arc<BusyClock> {
        static PROCESS: LazyLock<Arc<BusyClock>> = LazyLock::new(Arc::default);
        &PROCESS
    }

    /// Busy until the guard drops. Taken before the wait for the lock.
    pub(crate) fn enter(&self) -> BusyGuard<'_> {
        self.enter_at(Instant::now());
        BusyGuard(self)
    }

    pub(crate) fn busy_for(&self) -> Duration {
        self.busy_for_at(Instant::now())
    }

    fn enter_at(&self, now: Instant) {
        let mut inner = self.lock();
        inner.users += 1;
        inner.since = Some(now);
    }

    fn leave_at(&self, now: Instant) {
        let mut inner = self.lock();
        inner.users = inner.users.saturating_sub(1);
        if inner.users == 0
            && let Some(since) = inner.since.take()
        {
            inner.total += now.saturating_duration_since(since);
        }
    }

    fn busy_for_at(&self, now: Instant) -> Duration {
        let inner = self.lock();
        let running = inner
            .since
            .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        inner.total + running
    }

    #[cfg(test)]
    pub(crate) fn users(&self) -> usize {
        self.lock().users
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BusyInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Debug)]
pub(crate) struct BusyGuard<'a>(&'a BusyClock);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.leave_at(Instant::now());
    }
}

/// The age of one command, from the moment this is made.
pub(crate) struct CommandClock {
    state: AppState,
    forgiven: Mutex<Forgiven>,
}

impl CommandClock {
    pub(crate) fn start(state: &AppState) -> Self {
        Self {
            state: state.clone(),
            forgiven: Mutex::new(Forgiven::from(state.database.busy_for())),
        }
    }

    /// `elapsed` without the database's share. The caller measures `elapsed`
    /// with the clock its own timer runs on.
    pub(crate) fn age(&self, elapsed: Duration) -> Duration {
        let captures = capture_runs(&self.state);
        let busy_for = self.state.database.busy_for();
        let mut forgiven = self
            .forgiven
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = forgiven.look(busy_for, captures);
        elapsed
    }
}

/// What one command was forgiven so far.
#[derive(Debug, Default)]
struct Forgiven {
    /// The database's busy time at the last look.
    seen: Duration,
    total: Duration,
    /// The part of `total` in which nothing was captured.
    idle: Duration,
}

impl Forgiven {
    fn from(seen: Duration) -> Self {
        Self {
            seen,
            ..Self::default()
        }
    }

    /// Adds what came since the last look. Time forgiven during a capture
    /// stays forgiven after it: only idle time counts against the bound.
    fn look(&mut self, busy_for: Duration, captures: bool) -> Duration {
        let mut more = busy_for.saturating_sub(self.seen);
        self.seen = self.seen.max(busy_for);
        if !captures {
            more = more.min(IDLE_DATABASE_WAIT.saturating_sub(self.idle));
            self.idle += more;
        }
        self.total += more;
        if !captures {
            self.total = self.total.min(IDLE_DATABASE_WAIT);
        }
        self.total
    }
}

/// A recording, a livestream, Clips, or a cloud room on air from here (which
/// runs no FFmpeg on this computer): what a recycle would cut off. Read from
/// the deadline's own thread too, so it never waits for the cloud show.
fn capture_runs(state: &AppState) -> bool {
    if !state.capture_interruption.capture_admission_is_idle() {
        return true;
    }
    let status = match state.cloud_show.try_lock() {
        Ok(show) => show.status(),
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().status(),
        // Somebody works on it right now. Only database time is forgiven, so
        // a wrong "yes" costs a wedged engine nothing but this look.
        Err(TryLockError::WouldBlock) => return false,
    };
    status.room_activity().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn waiters_that_overlap_count_once() {
        let clock = BusyClock::default();
        let start = Instant::now();
        clock.enter_at(start);
        clock.enter_at(start + secs(1));
        clock.enter_at(start + secs(2));
        assert_eq!(clock.busy_for_at(start + secs(3)), secs(3));
        clock.leave_at(start + secs(4));
        clock.leave_at(start + secs(5));
        clock.leave_at(start + secs(6));
        assert_eq!(clock.busy_for_at(start + secs(9)), secs(6), "free since");
        clock.enter_at(start + secs(10));
        assert_eq!(clock.busy_for_at(start + secs(11)), secs(7));
    }

    #[test]
    fn a_busy_guard_ends_with_its_holder() {
        let clock = BusyClock::default();
        let first = clock.enter();
        let second = clock.enter();
        assert_eq!(clock.users(), 2);
        drop(first);
        drop(second);
        assert_eq!(clock.users(), 0);
        let after = clock.busy_for();
        assert_eq!(clock.busy_for(), after, "it stands still when free");
    }

    #[test]
    fn a_wait_during_a_capture_has_no_bound() {
        let mut forgiven = Forgiven::from(secs(5));
        assert_eq!(forgiven.look(secs(605), true), secs(600));
    }

    #[test]
    fn an_idle_wait_is_forgiven_up_to_its_bound() {
        let mut forgiven = Forgiven::from(secs(5));
        assert_eq!(forgiven.look(secs(45), false), secs(40));
        assert_eq!(forgiven.look(secs(605), false), IDLE_DATABASE_WAIT);
    }

    #[test]
    fn a_capture_or_a_cloud_show_in_use_counts_as_running() {
        let (events, _) = tokio::sync::broadcast::channel(16);
        let state = AppState::new(
            "test-token".to_string(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        assert!(!capture_runs(&state));
        let show = crate::cloud_show::lock(&state.cloud_show);
        assert!(capture_runs(&state), "it never waits for the cloud show");
        drop(show);
        let starting = state
            .capture_interruption
            .try_begin_session_start()
            .expect("idle admission");
        assert!(capture_runs(&state));
        drop(starting);
        assert!(!capture_runs(&state));
    }

    /// The end of a recording must not take back what was forgiven during it:
    /// the command would be over its limit at once.
    #[test]
    fn the_end_of_a_capture_takes_nothing_back() {
        let mut forgiven = Forgiven::default();
        assert_eq!(forgiven.look(secs(300), true), secs(300));
        assert_eq!(forgiven.look(secs(310), false), secs(310));
        assert_eq!(forgiven.look(secs(900), false), secs(360));
    }
}
