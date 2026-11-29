//! S4.M1 (plan 260 D4, owner R5): a UI crash never ends a live session.
//!
//! The backend's supervisor is the app that started it
//! (`VIDEORC_SUPERVISOR_PID`). Until now the supervisor's death always ended
//! the backend: the watchdog thread aborted 5 s later, and on macOS and Linux
//! the async orphan path ran the graceful shutdown first, which finalized the
//! take and ended the stream. That exit is the orphan-device guarantee (an
//! orphaned backend held the camera, microphone and ScreenCaptureKit and
//! starved the next app), and it stays for every backend with no session.
//!
//! With a recording or a stream running, the backend now **holds the
//! session** instead: it keeps recording and streaming, writes nothing to the
//! dead app's pipes, and waits, up to [`hold_limit`], for a relaunched app to
//! adopt it (`backend.supervisor.adopt`, which makes the new app the
//! supervisor). The rendezvous beside the database
//! (`crate::backend_rendezvous`) is how the new app finds it. When the
//! session ends while held, or the hold runs out, the backend exits as it
//! does today (graceful finalization first, then the hard edge).
//!
//! One decision, [`verdict`], drives both the plain watchdog thread (which
//! must keep working when the async runtime wedges) and the async graceful
//! path, so they never disagree.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// With no session, the backend exits this long after its supervisor dies
/// (today's guarantee).
pub(crate) const NO_SESSION_EXIT_GRACE: Duration = Duration::from_secs(5);
/// The async graceful path's own hard edge once it starts the shutdown.
pub(crate) const GRACEFUL_EXIT_GRACE: Duration = Duration::from_secs(10);
/// How long a held session waits for an app to adopt it by default.
pub(crate) const DEFAULT_HOLD_LIMIT: Duration = Duration::from_secs(15 * 60);
/// Overrides [`DEFAULT_HOLD_LIMIT`] in seconds (the crash smoke shortens it).
pub(crate) const HOLD_LIMIT_ENV: &str = "VIDEORC_ORPHAN_SESSION_HOLD_SECS";
/// How often the watchdog thread and the async path look.
pub(crate) const POLL: Duration = Duration::from_secs(1);

/// What the backend does about its supervisor right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The supervisor is alive.
    Supervised,
    /// The supervisor is gone and a session runs: keep it, wait for an app.
    Holding,
    /// The supervisor is gone with no session (or the hold ran out): exit.
    Exit,
}

/// The decision. Pure.
pub(crate) fn verdict(
    supervisor_alive: bool,
    session_running: bool,
    held_for: Option<Duration>,
    hold_limit: Duration,
) -> Verdict {
    if supervisor_alive {
        return Verdict::Supervised;
    }
    if session_running && held_for.is_none_or(|held| held < hold_limit) {
        return Verdict::Holding;
    }
    Verdict::Exit
}

/// [`HOLD_LIMIT_ENV`] read as seconds, clamped to 1 s..24 h; the default
/// otherwise. Pure.
pub(crate) fn parse_hold_limit(value: Option<&str>) -> Duration {
    value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map(|seconds| Duration::from_secs(seconds.clamp(1, 24 * 60 * 60)))
        .unwrap_or(DEFAULT_HOLD_LIMIT)
}

pub(crate) fn hold_limit() -> Duration {
    parse_hold_limit(std::env::var(HOLD_LIMIT_ENV).ok().as_deref())
}

/// The supervisor's pid (0: none, a bare `cargo run`).
static SUPERVISOR_PID: AtomicU32 = AtomicU32::new(0);
/// An app adopted this backend: its parent is launchd (or the subreaper) for
/// good, so only the supervisor's pid says whether it lives.
static ADOPTED: AtomicBool = AtomicBool::new(false);
/// A recording or stream runs (or a take is finalizing). Published by the
/// async tracker in `main.rs`; the watchdog thread reads it without the
/// runtime.
static SESSION_RUNNING: AtomicBool = AtomicBool::new(false);
/// When the current hold started.
static HOLDING_SINCE: Mutex<Option<Instant>> = Mutex::new(None);

pub(crate) fn set_session_running(running: bool) {
    SESSION_RUNNING.store(running, Ordering::Release);
}

pub(crate) fn session_running() -> bool {
    SESSION_RUNNING.load(Ordering::Acquire)
}

/// Reads `VIDEORC_SUPERVISOR_PID` once, at start.
pub(crate) fn init_from_env() {
    let pid = std::env::var("VIDEORC_SUPERVISOR_PID")
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|pid| *pid > 1)
        .unwrap_or(0);
    SUPERVISOR_PID.store(pid, Ordering::Release);
    #[cfg(windows)]
    windows_watch::open(pid);
}

/// `backend.supervisor.adopt`: `pid` (a live app) is the supervisor from
/// now on, and a hold ends.
pub(crate) fn adopt(pid: u32) -> Result<(), String> {
    if pid <= 1 {
        return Err("The supervisor's pid must be a process id above 1.".to_string());
    }
    if !process_alive(pid) {
        return Err(format!("Process {pid} is not running."));
    }
    #[cfg(windows)]
    windows_watch::open(pid);
    SUPERVISOR_PID.store(pid, Ordering::Release);
    ADOPTED.store(true, Ordering::Release);
    let held = HOLDING_SINCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    tracing::info!(
        "[supervisor] adopted by pid {pid}{}",
        held.map(|since| format!(" after holding the session {} s", since.elapsed().as_secs()))
            .unwrap_or_default()
    );
    Ok(())
}

/// One look: the verdict now, with the hold started or ended to match.
pub(crate) fn tick(now: Instant) -> Verdict {
    let alive = supervisor_alive();
    let running = session_running();
    let mut holding = HOLDING_SINCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if alive {
        *holding = None;
        return Verdict::Supervised;
    }
    let held_for = holding.map(|since| now.saturating_duration_since(since));
    let decided = verdict(alive, running, held_for, hold_limit());
    if decided == Verdict::Holding && holding.is_none() {
        *holding = Some(now);
        drop(holding);
        on_hold_started();
    }
    decided
}

/// The supervisor died with a session running: from now on nothing may
/// write to its pipes (a write to a broken pipe fails, and `println!` /
/// `eprintln!` panic on that), so stdout and stderr go to the null device.
/// The log file keeps every line.
fn on_hold_started() {
    quiet_stdio();
    tracing::warn!(
        "[supervisor] the app is gone with a session running: holding it for up to {} s for an app to adopt this backend",
        hold_limit().as_secs()
    );
}

/// Whether the supervisor lives, on Unix. Pure. Launchd (or init) adopted
/// this backend: the app that started it is gone, unless an app adopted it
/// since (then only that app's pid counts). Under a Linux subreaper the
/// parent never becomes 1, so the pid check alone catches the death.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn unix_supervisor_alive(
    parent_is_init: bool,
    adopted: bool,
    pid: u32,
    pid_alive: impl Fn(u32) -> bool,
) -> bool {
    if parent_is_init && !adopted {
        return false;
    }
    pid <= 1 || pid_alive(pid)
}

/// The supervisor died after a hold started (an adopt clears it): the take
/// may need the graceful path's longer finalization.
fn was_holding() -> bool {
    HOLDING_SINCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some()
}

fn supervisor_alive() -> bool {
    let pid = SUPERVISOR_PID.load(Ordering::Acquire);
    #[cfg(unix)]
    {
        unix_supervisor_alive(
            std::os::unix::process::parent_id() == 1,
            ADOPTED.load(Ordering::Acquire),
            pid,
            process_alive,
        )
    }
    #[cfg(windows)]
    {
        // No supervisor (a bare `cargo run`): nothing to watch.
        pid <= 1 || windows_watch::alive()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks that the process exists.
        let result = unsafe { libc::kill(pid as i32, 0) };
        !(result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH))
    }
    #[cfg(windows)]
    {
        windows_watch::pid_alive(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

fn quiet_stdio() {
    #[cfg(unix)]
    {
        // SAFETY: open and dup2 on file descriptors this process owns.
        unsafe {
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
            if null >= 0 {
                libc::dup2(null, libc::STDOUT_FILENO);
                libc::dup2(null, libc::STDERR_FILENO);
                if null > libc::STDERR_FILENO {
                    libc::close(null);
                }
            }
        }
    }
    #[cfg(windows)]
    windows_watch::quiet_stdio();
}

/// The watchdog thread: a plain thread, not a task, because a wedged runtime
/// stops polling exactly when the process most needs to die.
pub(crate) fn spawn_watchdog_thread(hard_abort_after: fn(Duration) -> !) {
    std::thread::spawn(move || {
        loop {
            if tick(Instant::now()) == Verdict::Exit {
                // Give the async graceful path a moment, then exit
                // unconditionally; teardown releases every capture device.
                // A hold that ended (the session stopped, or the limit ran
                // out) may have a take to finalize: the graceful path's
                // longer edge.
                hard_abort_after(if was_holding() {
                    GRACEFUL_EXIT_GRACE
                } else {
                    NO_SESSION_EXIT_GRACE
                });
            }
            std::thread::sleep(POLL);
        }
    });
}

/// Resolves when the backend must shut down for its supervisor (the async
/// graceful path: finalize the take, close the stream), arming the hard edge
/// first in case the graceful path wedges.
pub(crate) async fn supervisor_lost(hard_abort_after: fn(Duration) -> !) {
    loop {
        if tick(Instant::now()) == Verdict::Exit {
            std::thread::spawn(move || hard_abort_after(GRACEFUL_EXIT_GRACE));
            return;
        }
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(windows)]
mod windows_watch {
    use std::sync::Mutex;

    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_WRITE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    use windows::core::w;

    /// The supervisor's process handle (as an integer: `HANDLE` isn't
    /// `Send`), or `None` when it could not be opened (treated as dead).
    static SUPERVISOR: Mutex<Option<isize>> = Mutex::new(None);

    fn open_handle(pid: u32) -> Option<HANDLE> {
        // SAFETY: a synchronize-only handle to another process.
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok()
    }

    pub(super) fn open(pid: u32) {
        let next = (pid > 1).then(|| open_handle(pid)).flatten();
        let mut slot = SUPERVISOR
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(old) = slot.take() {
            // SAFETY: a handle this module opened.
            let _ = unsafe { CloseHandle(HANDLE(old as *mut _)) };
        }
        *slot = next.map(|handle| handle.0 as isize);
    }

    pub(super) fn alive() -> bool {
        let slot = SUPERVISOR
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Unopenable (already gone, or unwaitable): dead, rather than
        // running unsupervised with live devices.
        let Some(raw) = *slot else {
            return false;
        };
        // SAFETY: a live handle this module owns; a zero wait only polls.
        let waited = unsafe { WaitForSingleObject(HANDLE(raw as *mut _), 0) };
        waited == WAIT_TIMEOUT
    }

    pub(super) fn pid_alive(pid: u32) -> bool {
        match open_handle(pid) {
            Some(handle) => {
                // SAFETY: the handle just opened.
                let running = unsafe { WaitForSingleObject(handle, 0) } == WAIT_TIMEOUT;
                let _ = unsafe { CloseHandle(handle) };
                running
            }
            None => false,
        }
    }

    pub(super) fn quiet_stdio() {
        // SAFETY: the null device, opened for writing; SetStdHandle on this
        // process's own standard handles (std reads them at each write).
        unsafe {
            if let Ok(null) = CreateFileW(
                w!("NUL"),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            ) {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, null);
                let _ = SetStdHandle(STD_ERROR_HANDLE, null);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(60);

    #[test]
    fn a_live_supervisor_is_supervised_whatever_runs() {
        assert_eq!(verdict(true, false, None, LIMIT), Verdict::Supervised);
        assert_eq!(
            verdict(true, true, Some(LIMIT * 2), LIMIT),
            Verdict::Supervised
        );
    }

    #[test]
    fn with_no_session_a_lost_supervisor_still_exits() {
        // The orphan-device guarantee: nothing holds the camera for nobody.
        assert_eq!(verdict(false, false, None, LIMIT), Verdict::Exit);
        assert_eq!(
            verdict(false, false, Some(Duration::ZERO), LIMIT),
            Verdict::Exit
        );
    }

    #[test]
    fn a_running_session_is_held_until_the_limit() {
        assert_eq!(verdict(false, true, None, LIMIT), Verdict::Holding);
        assert_eq!(
            verdict(false, true, Some(LIMIT - Duration::from_millis(1)), LIMIT),
            Verdict::Holding
        );
        assert_eq!(verdict(false, true, Some(LIMIT), LIMIT), Verdict::Exit);
    }

    #[test]
    fn a_held_session_that_ends_lets_the_backend_exit() {
        assert_eq!(
            verdict(false, false, Some(Duration::from_secs(3)), LIMIT),
            Verdict::Exit
        );
    }

    #[test]
    fn with_no_session_the_backend_is_gone_within_about_seven_seconds() {
        // Worst case: the supervisor dies just after a look, the next look
        // sees it, then the hard edge. The graceful path usually exits first.
        assert!(POLL + NO_SESSION_EXIT_GRACE <= Duration::from_secs(7));
        // The edge after a hold leaves the take's finalization more room.
        assert!(GRACEFUL_EXIT_GRACE > NO_SESSION_EXIT_GRACE);
    }

    #[test]
    fn the_hold_limit_reads_seconds_within_bounds() {
        assert_eq!(parse_hold_limit(None), DEFAULT_HOLD_LIMIT);
        assert_eq!(parse_hold_limit(Some("30")), Duration::from_secs(30));
        assert_eq!(parse_hold_limit(Some(" 0 ")), Duration::from_secs(1));
        assert_eq!(
            parse_hold_limit(Some("999999")),
            Duration::from_secs(24 * 60 * 60)
        );
        assert_eq!(parse_hold_limit(Some("soon")), DEFAULT_HOLD_LIMIT);
    }

    #[test]
    fn on_unix_launchd_as_parent_means_the_app_is_gone_until_an_app_adopts() {
        let alive = |_| true;
        assert!(!unix_supervisor_alive(true, false, 4242, alive));
        assert!(unix_supervisor_alive(true, true, 4242, alive));
        assert!(unix_supervisor_alive(false, false, 4242, alive));
    }

    #[test]
    fn under_a_linux_subreaper_the_dead_pid_alone_says_the_app_is_gone() {
        // The parent is the subreaper, never 1.
        let dead = |_| false;
        assert!(!unix_supervisor_alive(false, false, 4242, dead));
        assert!(!unix_supervisor_alive(false, true, 4242, dead));
    }

    #[test]
    fn with_no_supervisor_pid_only_launchd_as_parent_counts() {
        // A bare `cargo run`: nothing to watch but the parent.
        let never = |_| panic!("no pid to check");
        assert!(unix_supervisor_alive(false, false, 0, never));
        assert!(!unix_supervisor_alive(true, false, 0, never));
    }

    #[test]
    fn this_process_is_alive() {
        assert!(process_alive(std::process::id()));
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_the_handle_wait_sees_a_live_supervisor_and_a_missing_one() {
        windows_watch::open(std::process::id());
        assert!(windows_watch::alive());
        windows_watch::open(u32::MAX - 7);
        assert!(
            !windows_watch::alive(),
            "an unopenable supervisor counts as gone"
        );
        windows_watch::open(0);
        assert!(!windows_watch::alive());
    }

    #[test]
    fn adoption_refuses_a_pid_that_is_not_a_live_process() {
        assert!(adopt(0).is_err());
        assert!(adopt(1).is_err());
        // A pid far beyond any live process on a test machine.
        assert!(adopt(u32::MAX - 7).is_err());
    }
}
