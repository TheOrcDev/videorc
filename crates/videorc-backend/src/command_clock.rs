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
//!
//! A command that writes, copies or deletes files of its own (an import, a
//! copy of a recording) meets the same slow disk outside the database. While
//! something is captured, its whole time is left out ([`CommandWork`]).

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
/// The longest one. Each look says for the time since the last whether
/// something was captured, so it stays far below the shortest limit (10 s): a
/// command must not be over it the moment a recording ends.
const COMMAND_CLOCK_LOOK: Duration = Duration::from_secs(1);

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
        inner.since.get_or_insert(now);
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

/// What a command's time is spent on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandWork {
    /// The engine's own state, and the database.
    Engine,
    /// Files of its own. Judged per command, never through [`BusyClock`]: a
    /// long import must not hide a wedged command beside it.
    OwnFiles,
}

/// The age of one command, from the moment this is made.
pub(crate) struct CommandClock {
    state: AppState,
    work: CommandWork,
    forgiven: Mutex<Forgiven>,
}

impl CommandClock {
    pub(crate) fn start(state: &AppState, work: CommandWork) -> Self {
        Self {
            state: state.clone(),
            work,
            forgiven: Mutex::new(Forgiven::from(state.database.busy_for())),
        }
    }

    /// Why this command's age is less than its time, for the log.
    pub(crate) fn why_younger(&self) -> &'static str {
        match self.work {
            CommandWork::Engine => "a busy database (a slow disk)",
            CommandWork::OwnFiles => "a capture running beside its work on files",
        }
    }

    /// `elapsed` without the disk's share. The caller measures `elapsed` with
    /// the clock its own timer runs on.
    pub(crate) fn age(&self, elapsed: Duration) -> Duration {
        let captures = capture_runs(&self.state);
        let busy_for = self.state.database.busy_for();
        let mut forgiven = self
            .forgiven
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        elapsed.saturating_sub(forgiven.look(Look {
            elapsed,
            busy_for,
            captures,
            work: self.work,
        }))
    }
}

/// One look at a command.
#[derive(Debug, Clone, Copy)]
struct Look {
    elapsed: Duration,
    busy_for: Duration,
    captures: bool,
    work: CommandWork,
}

/// What one command was forgiven so far.
#[derive(Debug, Default)]
struct Forgiven {
    /// The database's busy time at the last look.
    seen: Duration,
    /// The command's own time at the last look.
    seen_elapsed: Duration,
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
    fn look(&mut self, now: Look) -> Duration {
        let waited = now.busy_for.saturating_sub(self.seen);
        let passed = now.elapsed.saturating_sub(self.seen_elapsed);
        // Both move on at every look, whichever counts: the database's part
        // of a capture must not be forgiven once more after it.
        self.seen = self.seen.max(now.busy_for);
        self.seen_elapsed = self.seen_elapsed.max(now.elapsed);
        let more = match (now.captures, now.work) {
            (true, CommandWork::OwnFiles) => {
                let _ = passed;
                waited
            }
            (true, CommandWork::Engine) => waited,
            (false, _) => {
                let more = waited.min(IDLE_DATABASE_WAIT.saturating_sub(self.idle));
                self.idle += more;
                more
            }
        };
        self.total += more;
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
        // Somebody works on it right now. A wrong "yes" forgives no more than
        // the time since the last look.
        Err(TryLockError::WouldBlock) => return true,
    };
    status.room_activity().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn waited(busy_for: u64, captures: bool) -> Look {
        Look {
            elapsed: secs(busy_for),
            busy_for: secs(busy_for),
            captures,
            work: CommandWork::Engine,
        }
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
        assert_eq!(forgiven.look(waited(605, true)), secs(600));
    }

    #[test]
    fn an_idle_wait_is_forgiven_up_to_its_bound() {
        let mut forgiven = Forgiven::from(secs(5));
        assert_eq!(forgiven.look(waited(45, false)), secs(40));
        assert_eq!(forgiven.look(waited(605, false)), IDLE_DATABASE_WAIT);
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
        assert_eq!(forgiven.look(waited(300, true)), secs(300));
        assert_eq!(forgiven.look(waited(310, false)), secs(310));
        assert_eq!(forgiven.look(waited(900, false)), secs(360));
    }

    /// The disk under an import is as slow as the one under the database. Its
    /// time counts again from the capture's end, and none of it twice.
    #[test]
    fn work_on_files_is_forgiven_for_as_long_as_something_is_captured() {
        let look = |elapsed, busy_for, captures| Look {
            elapsed: secs(elapsed),
            busy_for: secs(busy_for),
            captures,
            work: CommandWork::OwnFiles,
        };
        let mut forgiven = Forgiven::default();
        assert_eq!(forgiven.look(look(10, 0, true)), secs(10));
        assert_eq!(forgiven.look(look(300, 200, true)), secs(300));
        assert_eq!(forgiven.look(look(310, 200, false)), secs(300), "it ended");
        assert_eq!(forgiven.look(look(320, 204, false)), secs(304));
    }
}
