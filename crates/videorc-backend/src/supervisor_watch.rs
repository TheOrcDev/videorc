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
use std::sync::atomic::{AtomicBool, Ordering};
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

/// [`HOLD_LIMIT_ENV`] read as seconds, clamped to 1 s..[`DEFAULT_HOLD_LIMIT`]
/// (it only ever shortens the hold, e.g. for the crash smoke: a leaked
/// environment variable can never keep devices held longer); the default
/// otherwise. Pure.
pub(crate) fn parse_hold_limit(value: Option<&str>) -> Duration {
    value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map(|seconds| Duration::from_secs(seconds.clamp(1, DEFAULT_HOLD_LIMIT.as_secs())))
        .unwrap_or(DEFAULT_HOLD_LIMIT)
}

pub(crate) fn hold_limit() -> Duration {
    parse_hold_limit(std::env::var(HOLD_LIMIT_ENV).ok().as_deref())
}

/// The app that supervises this backend: its pid (0: none, a bare `cargo
/// run`) and, on Unix, its kernel start time when it was recorded, so a pid
/// the OS hands to another process later never reads as the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Supervisor {
    pid: u32,
    start: Option<u64>,
}

static SUPERVISOR: Mutex<Supervisor> = Mutex::new(Supervisor {
    pid: 0,
    start: None,
});
/// An app adopted this backend: its parent is launchd (or the subreaper) for
/// good, so only the supervisor's own identity says whether it lives.
static ADOPTED: AtomicBool = AtomicBool::new(false);

fn supervisor() -> Supervisor {
    *SUPERVISOR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn set_supervisor(next: Supervisor) {
    *SUPERVISOR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
}
/// A recording or stream runs (or a take is finalizing). Published by the
/// async tracker in `main.rs`; the watchdog thread reads it without the
/// runtime.
static SESSION_RUNNING: AtomicBool = AtomicBool::new(false);
/// When the current hold started.
static HOLDING_SINCE: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether a session runs, for the hold and for an adopt: an active
/// session that is not the Clips replay ring alone (`replay_only`; a
/// stream-only session is not, since `StartSessionParams::replay_only`
/// needs both record and stream off), or a take still finalizing. Pure.
pub(crate) fn session_counts(active_replay_only: Option<bool>, finalizing: bool) -> bool {
    active_replay_only == Some(false) || finalizing
}

pub(crate) fn set_session_running(running: bool) {
    SESSION_RUNNING.store(running, Ordering::Release);
}

pub(crate) fn session_running() -> bool {
    SESSION_RUNNING.load(Ordering::Acquire)
}

/// Reads `VIDEORC_SUPERVISOR_PID` once, at start.
/// A supervisor pid as `VIDEORC_SUPERVISOR_PID` gives it: a process id above
/// 1 that fits a `pid_t`, or 0 (none). Above `i32::MAX` it would become a
/// negative `pid_t`, and `kill(-1, 0)` succeeds (it signals every process the
/// backend may signal), so the supervisor would look alive forever. Pure.
pub(crate) fn parse_supervisor_pid(value: Option<&str>) -> u32 {
    value
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|pid| *pid > 1 && *pid <= i32::MAX as u32)
        .unwrap_or(0)
}

pub(crate) fn init_from_env() {
    let pid = parse_supervisor_pid(std::env::var("VIDEORC_SUPERVISOR_PID").ok().as_deref());
    #[cfg(unix)]
    let start = match unix_look(pid) {
        UnixProcess::Running(start) if pid > 1 => start,
        _ => None,
    };
    #[cfg(not(unix))]
    let start = None;
    set_supervisor(Supervisor { pid, start });
    #[cfg(windows)]
    windows_watch::open(pid);
}

/// `backend.supervisor.adopt`: `pid` (a live app) is the supervisor from
/// now on, and a hold ends.
/// Why an adopt was refused. `Final`: the same request is always refused
/// (the adopter answers a proved "not adopted" and stops). `Transient`: a read
/// that may succeed on the next try; never final, because a final "no" makes
/// the relaunched app reap a backend that holds a live session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AdoptRefusal {
    Final(String),
    Transient(String),
}

impl AdoptRefusal {
    pub(crate) fn message(&self) -> &str {
        match self {
            AdoptRefusal::Final(message) | AdoptRefusal::Transient(message) => message,
        }
    }
}

impl std::fmt::Display for AdoptRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

pub(crate) fn adopt(pid: u32) -> Result<(), AdoptRefusal> {
    if pid <= 1 || pid > i32::MAX as u32 {
        return Err(AdoptRefusal::Final(
            "The supervisor's pid must be a process id above 1 that fits a pid_t.".to_string(),
        ));
    }
    if pid == std::process::id() {
        return Err(AdoptRefusal::Final(
            "The backend can't supervise itself.".to_string(),
        ));
    }
    // The adopting app's identity, read now: from here on only that process
    // (not whatever later holds its pid) counts as the supervisor.
    // An identity that can't be read is refused, never taken as pid-only:
    // after an adopt the parent-is-init rule no longer applies, so a pid-only
    // watch would read a reused pid as the supervisor.
    #[cfg(unix)]
    let start = Some(adopted_start(
        pid,
        unix_look(pid),
        unix_look(std::process::id()).start(),
        START_CLOCK_STEP_SLACK,
    )?);
    #[cfg(not(unix))]
    let start = {
        if !process_alive(pid) {
            return Err(AdoptRefusal::Transient(format!(
                "Process {pid} is not running."
            )));
        }
        None
    };
    #[cfg(windows)]
    windows_watch::open(pid);
    set_supervisor(Supervisor { pid, start });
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

/// What one look at a pid finds on Unix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) enum UnixProcess {
    /// Gone, a zombie, or not ours to signal (`EPERM`: another user's
    /// process holds the pid now).
    Gone,
    /// Ours and running, with its kernel start time when it could be read.
    Running(Option<u64>),
}

impl UnixProcess {
    /// The start time, when running and readable.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn start(self) -> Option<u64> {
        match self {
            UnixProcess::Running(start) => start,
            UnixProcess::Gone => None,
        }
    }
}

/// Whether the supervisor lives, on Unix. Pure. Launchd (or init) adopted
/// this backend: the app that started it is gone, unless an app adopted it
/// since (then only that app's identity counts). Under a Linux subreaper the
/// parent never becomes 1, so the identity check alone catches the death. A
/// running process whose start time differs from the recorded one holds a
/// reused pid: the supervisor is gone (macOS pids wrap at 99,999).
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn unix_supervisor_alive(
    parent_is_init: bool,
    adopted: bool,
    pid: u32,
    recorded_start: Option<u64>,
    look: impl Fn(u32) -> UnixProcess,
) -> bool {
    if parent_is_init && !adopted {
        return false;
    }
    if pid <= 1 {
        return true;
    }
    match look(pid) {
        UnixProcess::Gone => false,
        UnixProcess::Running(Some(now)) => recorded_start.is_none_or(|recorded| recorded == now),
        // The start time can't be read now (it always can for our own
        // user's live process, after the retries in `unix_start`). With an
        // identity on record that is no proof the supervisor still runs, and
        // a Supervised verdict has no limit: gone. With none on record (a
        // start-up read failed) only the pid and the parent rule remain.
        UnixProcess::Running(None) => recorded_start.is_none(),
    }
}

/// How far a start time may read *before* this backend's and still count as
/// a relaunch, in the units [`UnixProcess`] start times use on this platform.
/// macOS reads `p_starttime`, wall-clock microseconds: a small backwards
/// clock step (NTP) between the backend's start and the relaunch can make the
/// new app look older, so 2 s of slack. Linux reads ticks since boot, which
/// never step back: no slack. A long-lived process (Finder, a shell) started
/// minutes or days before the backend, far outside either.
#[cfg(target_os = "macos")]
pub(crate) const START_CLOCK_STEP_SLACK: u64 = 2_000_000;
// Only adopt()'s Unix branch reads it; Windows watches the process handle.
#[cfg(not(target_os = "macos"))]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) const START_CLOCK_STEP_SLACK: u64 = 0;

/// The identity an adopt records on Unix: the start time, or a refusal when
/// the process is gone, its start time can't be read, or it started before
/// this backend (`own_start`, less `slack` for a clock step): the app that
/// adopts is always a relaunch, so a long-lived process (Finder, a shell)
/// never becomes the supervisor. Pure.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn adopted_start(
    pid: u32,
    look: UnixProcess,
    own_start: Option<u64>,
    slack: u64,
) -> Result<u64, AdoptRefusal> {
    match look {
        // Deterministic: the adopter's start never moves.
        UnixProcess::Running(Some(start))
            if own_start.is_some_and(|own| start.saturating_add(slack) < own) =>
        {
            Err(AdoptRefusal::Final(format!(
                "Process {pid} started before this backend, so it isn't a relaunched app."
            )))
        }
        UnixProcess::Running(Some(start)) => Ok(start),
        // Transient: a read that may work next time. Never pid-only (that
        // would reopen the reuse hole), and never final (that would end a
        // held session).
        UnixProcess::Running(None) => Err(AdoptRefusal::Transient(format!(
            "Process {pid}'s start time can't be read, so it can't be watched safely."
        ))),
        UnixProcess::Gone => Err(AdoptRefusal::Transient(format!(
            "Process {pid} is not running."
        ))),
    }
}

/// `/proc/<pid>/stat`'s state and start time (field 22, clock ticks since
/// boot), read after the command name's last `)`. Pure.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn linux_stat(stat: &str) -> UnixProcess {
    let Some((_, rest)) = stat.rsplit_once(')') else {
        return UnixProcess::Running(None);
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if matches!(fields.first(), Some(&"Z") | Some(&"X")) {
        return UnixProcess::Gone;
    }
    // Field 3 (the state) is index 0, so field 22 is index 19.
    UnixProcess::Running(fields.get(19).and_then(|field| field.parse().ok()))
}

/// This backend's own kernel start time (the identity the token-free
/// proofs bind to, `crate::supervisor_http`); `None` where it can't be read
/// (Windows has the process handle instead).
/// Read once, at the first ask (the bootstrap's), so every proof and the
/// `READY` line name the same identity: a later transient read failure must
/// never make this backend disown itself.
pub(crate) fn own_start() -> Option<u64> {
    static OWN_START: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *OWN_START.get_or_init(|| {
        #[cfg(unix)]
        {
            unix_look(std::process::id()).start()
        }
        #[cfg(not(unix))]
        {
            None
        }
    })
}

#[cfg(unix)]
fn unix_look(pid: u32) -> UnixProcess {
    if pid <= 1 {
        return UnixProcess::Gone;
    }
    // SAFETY: signal 0 only asks whether the process exists and is ours to
    // signal; ESRCH (gone) and EPERM (another user's) both fail.
    if unsafe { libc::kill(pid as libc::pid_t, 0) } != 0 {
        return UnixProcess::Gone;
    }
    unix_start(pid)
}

/// [`unix_start_once`], retried twice 10 ms apart while unreadable, so a
/// transient read failure never reads a live supervisor as gone.
#[cfg(unix)]
fn unix_start(pid: u32) -> UnixProcess {
    let mut look = unix_start_once(pid);
    for _ in 0..2 {
        if look != UnixProcess::Running(None) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        look = unix_start_once(pid);
    }
    look
}

/// macOS: `sysctl(KERN_PROC_PID)` first, which answers for a zombie too
/// (`proc_pidinfo` fails on one, measured on the sentinel), then
/// `proc_pidinfo` if the sysctl answer can't be read.
#[cfg(target_os = "macos")]
fn unix_start_once(pid: u32) -> UnixProcess {
    macos_kinfo(pid).unwrap_or_else(|| macos_bsdinfo(pid))
}

/// `sizeof(struct kinfo_proc)` on 64-bit macOS. An answer of any other size
/// is not the struct the offsets below were taken from.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const KINFO_PROC_SIZE: usize = 648;

/// `kinfo_proc` begins with `extern_proc`: `p_starttime` (a `timeval`, the
/// `p_un` union) at 0, `p_stat` at 36, `p_pid` at 40 on 64-bit macOS. libc
/// has no `kinfo_proc` for Apple, so the fields are read at those offsets,
/// only from an answer of exactly [`KINFO_PROC_SIZE`] bytes, and the pid read
/// back must be the one asked for (two layout checks).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn macos_kinfo_parse(bytes: &[u8], pid: u32) -> Option<UnixProcess> {
    if bytes.len() != KINFO_PROC_SIZE {
        return None;
    }
    const STARTTIME_SEC: usize = 0;
    const STARTTIME_USEC: usize = 8;
    const STAT: usize = 36;
    const PID: usize = 40;
    const SZOMB: u8 = 5;
    let i32_at = |offset: usize| -> Option<i32> {
        Some(i32::from_ne_bytes(
            bytes.get(offset..offset + 4)?.try_into().ok()?,
        ))
    };
    let i64_at = |offset: usize| -> Option<i64> {
        Some(i64::from_ne_bytes(
            bytes.get(offset..offset + 8)?.try_into().ok()?,
        ))
    };
    if i32_at(PID)? != pid as i32 {
        return None;
    }
    if *bytes.get(STAT)? == SZOMB {
        return Some(UnixProcess::Gone);
    }
    let seconds = i64_at(STARTTIME_SEC)?;
    let micros = i32_at(STARTTIME_USEC)?;
    if seconds <= 0 || !(0..1_000_000).contains(&micros) {
        return Some(UnixProcess::Running(None));
    }
    Some(UnixProcess::Running(Some(
        (seconds as u64)
            .saturating_mul(1_000_000)
            .saturating_add(micros as u64),
    )))
}

#[cfg(target_os = "macos")]
fn macos_kinfo(pid: u32) -> Option<UnixProcess> {
    let mut name = [
        libc::CTL_KERN,
        libc::KERN_PROC,
        libc::KERN_PROC_PID,
        pid as libc::c_int,
    ];
    // Room to spare: a larger answer than KINFO_PROC_SIZE is read and then
    // refused by the parse, never truncated into a valid-looking one.
    let mut buffer = [0u8; 1024];
    let mut size: libc::size_t = buffer.len();
    // SAFETY: a four-element MIB, and a buffer whose size is passed with it.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            name.len() as libc::c_uint,
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    if size > buffer.len() {
        return None;
    }
    // 0 is "no such process"; any other size but kinfo_proc's means this
    // macOS changed the struct: say so once, then fall back to proc_pidinfo.
    if size != 0 && size != KINFO_PROC_SIZE {
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "[supervisor] sysctl(KERN_PROC_PID) answered {size} bytes, not kinfo_proc's {KINFO_PROC_SIZE}: reading the start time with proc_pidinfo instead"
            );
        }
    }
    macos_kinfo_parse(&buffer[..size], pid)
}

#[cfg(target_os = "macos")]
fn macos_bsdinfo(pid: u32) -> UnixProcess {
    // SAFETY: a zeroed plain struct, and its exact size passed with it.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if read != size {
        return UnixProcess::Running(None);
    }
    if info.pbi_status == libc::SZOMB {
        return UnixProcess::Gone;
    }
    UnixProcess::Running(Some(
        info.pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(info.pbi_start_tvusec),
    ))
}

#[cfg(target_os = "linux")]
fn unix_start_once(pid: u32) -> UnixProcess {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => linux_stat(&stat),
        Err(_) => UnixProcess::Running(None),
    }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn unix_start_once(_pid: u32) -> UnixProcess {
    UnixProcess::Running(None)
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
    let Supervisor { pid, start } = supervisor();
    #[cfg(unix)]
    {
        unix_supervisor_alive(
            std::os::unix::process::parent_id() == 1,
            ADOPTED.load(Ordering::Acquire),
            pid,
            start,
            unix_look,
        )
    }
    #[cfg(windows)]
    {
        // The handle is bound to the process itself, so no start time is
        // needed. No supervisor (a bare `cargo run`): nothing to watch.
        let _ = start;
        pid <= 1 || windows_watch::alive()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (pid, start);
        true
    }
}

#[cfg_attr(unix, allow(dead_code))]
fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        matches!(unix_look(pid), UnixProcess::Running(_))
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
        assert_eq!(parse_hold_limit(Some("999999")), DEFAULT_HOLD_LIMIT);
        assert_eq!(parse_hold_limit(Some("901")), DEFAULT_HOLD_LIMIT);
        assert_eq!(parse_hold_limit(Some("soon")), DEFAULT_HOLD_LIMIT);
    }

    const STARTED: Option<u64> = Some(1_700_000_000_000_000);

    #[test]
    fn on_unix_launchd_as_parent_means_the_app_is_gone_until_an_app_adopts() {
        let alive = |_| UnixProcess::Running(STARTED);
        assert!(!unix_supervisor_alive(true, false, 4242, STARTED, alive));
        assert!(unix_supervisor_alive(true, true, 4242, STARTED, alive));
        assert!(unix_supervisor_alive(false, false, 4242, STARTED, alive));
    }

    #[test]
    fn under_a_linux_subreaper_the_dead_pid_alone_says_the_app_is_gone() {
        // The parent is the subreaper, never 1.
        let dead = |_| UnixProcess::Gone;
        assert!(!unix_supervisor_alive(false, false, 4242, STARTED, dead));
        assert!(!unix_supervisor_alive(false, true, 4242, STARTED, dead));
    }

    #[test]
    fn a_reused_pid_is_not_the_supervisor() {
        // The adopting app crashed and its pid went to another process: alive,
        // but started at another time. The hold must start.
        let reused = |_| UnixProcess::Running(Some(1_700_000_999_000_000));
        assert!(!unix_supervisor_alive(false, true, 4242, STARTED, reused));
        assert!(!unix_supervisor_alive(false, false, 4242, STARTED, reused));
        // The same process, still running: supervised.
        let same = |_| UnixProcess::Running(STARTED);
        assert!(unix_supervisor_alive(false, true, 4242, STARTED, same));
        // An unreadable start time, with an identity on record, is no proof
        // the supervisor still runs: gone (a Supervised verdict has no cap).
        let unreadable = |_| UnixProcess::Running(None);
        assert!(!unix_supervisor_alive(
            false, true, 4242, STARTED, unreadable
        ));
        assert!(!unix_supervisor_alive(
            false, false, 4242, STARTED, unreadable
        ));
        // With none on record (a start-up read failed), the pid alone.
        assert!(unix_supervisor_alive(false, false, 4242, None, unreadable));
    }

    #[test]
    fn with_no_supervisor_pid_only_launchd_as_parent_counts() {
        // A bare `cargo run`: nothing to watch but the parent.
        let never = |_| panic!("no pid to check");
        assert!(unix_supervisor_alive(false, false, 0, None, never));
        assert!(!unix_supervisor_alive(true, false, 0, None, never));
    }

    #[test]
    fn linux_stat_reads_the_state_and_start_time() {
        // Fields from 3 on; starttime is field 22. The command may hold ") ".
        let stat = |state: &str| {
            format!(
                "4242 (videorc ) (x)) {state} 1 4242 4242 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 9 0 987654 1000 50"
            )
        };
        assert_eq!(linux_stat(&stat("S")), UnixProcess::Running(Some(987_654)));
        assert_eq!(linux_stat(&stat("R")), UnixProcess::Running(Some(987_654)));
        assert_eq!(
            linux_stat(&stat("Z")),
            UnixProcess::Gone,
            "a zombie is gone"
        );
        assert_eq!(linux_stat("garbage"), UnixProcess::Running(None));
    }

    #[cfg(unix)]
    #[test]
    fn this_process_runs_with_a_start_time_and_another_users_pid_is_not_ours() {
        let first = unix_look(std::process::id());
        assert!(matches!(first, UnixProcess::Running(Some(_))), "{first:?}");
        assert_eq!(
            unix_look(std::process::id()),
            first,
            "the start time is stable"
        );
        assert!(process_alive(std::process::id()));
        // Pid 1 belongs to root: EPERM, so never our supervisor (unless the
        // tests run as root, as in some containers).
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(unix_look(1), UnixProcess::Gone);
        }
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

    #[cfg(unix)]
    #[test]
    fn a_zombie_supervisor_is_gone() {
        // A child that exited and was not reaped yet: kill(pid, 0) still
        // succeeds, so the zombie check (SZOMB on macOS, state Z on Linux, or
        // an unreadable start time) must call it gone.
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        let deadline = Instant::now() + Duration::from_secs(5);
        while unix_look(pid) != UnixProcess::Gone && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Still unreaped here, so the pid can't have been reused yet.
        let look = unix_look(pid);
        let alive = unix_supervisor_alive(false, true, pid, STARTED, unix_look);
        let _ = child.wait();
        assert_eq!(look, UnixProcess::Gone, "a zombie reads as {look:?}");
        assert!(!alive, "a zombie supervisor reads as alive");
    }

    #[test]
    fn macos_kinfo_reads_the_start_the_state_and_checks_the_pid() {
        let kinfo = |sec: i64, usec: i32, stat: u8, pid: i32| {
            let mut bytes = vec![0u8; 648];
            bytes[0..8].copy_from_slice(&sec.to_ne_bytes());
            bytes[8..12].copy_from_slice(&usec.to_ne_bytes());
            bytes[36] = stat;
            bytes[40..44].copy_from_slice(&pid.to_ne_bytes());
            bytes
        };
        // SRUN (2): running, start = sec * 1e6 + usec.
        assert_eq!(
            macos_kinfo_parse(&kinfo(1_700_000_000, 250, 2, 4242), 4242),
            Some(UnixProcess::Running(Some(1_700_000_000_000_250)))
        );
        // SZOMB (5): gone.
        assert_eq!(
            macos_kinfo_parse(&kinfo(1_700_000_000, 250, 5, 4242), 4242),
            Some(UnixProcess::Gone)
        );
        // Another pid at the pid offset: the layout is not what we think.
        assert_eq!(
            macos_kinfo_parse(&kinfo(1_700_000_000, 250, 2, 7), 4242),
            None
        );
        // An empty answer (no such process) or a short one.
        assert_eq!(macos_kinfo_parse(&[], 4242), None);
        assert_eq!(macos_kinfo_parse(&[0u8; 20], 4242), None);
        // Any size but sizeof(kinfo_proc), even with the right pid at 40:
        // the offsets belong to the 648-byte struct only.
        for size in [44, 647, 649, 1024] {
            let mut bytes = kinfo(1_700_000_000, 250, 2, 4242);
            bytes.resize(size, 0);
            assert_eq!(macos_kinfo_parse(&bytes, 4242), None, "{size} bytes");
        }
    }

    /// The real kernel's answer is exactly KINFO_PROC_SIZE: a macOS whose
    /// kinfo_proc changes size fails here instead of parsing wrong offsets.
    #[cfg(target_os = "macos")]
    #[test]
    fn this_macos_answers_kern_proc_pid_with_the_struct_size_we_parse() {
        assert!(matches!(
            macos_kinfo(std::process::id()),
            Some(UnixProcess::Running(Some(_)))
        ));
    }

    #[test]
    fn a_stream_or_a_recording_is_a_session_but_the_clips_ring_alone_is_not() {
        assert!(
            session_counts(Some(false), false),
            "a recording or a stream"
        );
        assert!(!session_counts(Some(true), false), "the Clips ring alone");
        assert!(!session_counts(None, false));
        assert!(session_counts(None, true), "a take still finalizing");
    }

    #[test]
    fn an_adopt_records_the_start_time_or_refuses() {
        assert_eq!(
            adopted_start(4242, UnixProcess::Running(Some(7)), None, 0),
            Ok(7)
        );
        // A relaunched app started after this backend: adopted.
        assert_eq!(
            adopted_start(4242, UnixProcess::Running(Some(9)), Some(5), 0),
            Ok(9)
        );
        // One that started before it (Finder, a shell) never is: final.
        assert!(matches!(
            adopted_start(4242, UnixProcess::Running(Some(3)), Some(5), 0),
            Err(AdoptRefusal::Final(_))
        ));
        // Never pid-only after an adopt: that would reopen the reuse hole.
        // But an unreadable or vanished identity may read fine next time, so
        // it is transient, never a final "no" that ends a held session.
        assert!(matches!(
            adopted_start(4242, UnixProcess::Running(None), Some(5), 0),
            Err(AdoptRefusal::Transient(_))
        ));
        assert!(matches!(
            adopted_start(4242, UnixProcess::Gone, Some(5), 0),
            Err(AdoptRefusal::Transient(_))
        ));
    }

    #[test]
    fn an_out_of_range_or_self_adopter_is_refused_finally() {
        assert!(matches!(adopt(0), Err(AdoptRefusal::Final(_))));
        assert!(matches!(adopt(1), Err(AdoptRefusal::Final(_))));
        assert!(matches!(adopt(u32::MAX - 7), Err(AdoptRefusal::Final(_))));
        assert!(matches!(
            adopt(std::process::id()),
            Err(AdoptRefusal::Final(_))
        ));
    }

    #[test]
    fn a_small_backwards_clock_step_still_adopts_a_relaunch() {
        // macOS start times are wall-clock microseconds.
        const SECOND: u64 = 1_000_000;
        let backend = 1_700_000_000 * SECOND;
        let slack = 2 * SECOND;
        // The clock stepped back 1.5 s between the backend's start and the
        // relaunch: the new app reads 1.5 s older, inside the slack.
        let relaunch = backend - 3 * SECOND / 2;
        assert_eq!(
            adopted_start(
                4242,
                UnixProcess::Running(Some(relaunch)),
                Some(backend),
                slack
            ),
            Ok(relaunch)
        );
        // Exactly the slack: still a relaunch. Past it, never.
        assert!(
            adopted_start(
                4242,
                UnixProcess::Running(Some(backend - slack)),
                Some(backend),
                slack
            )
            .is_ok()
        );
        assert!(
            adopted_start(
                4242,
                UnixProcess::Running(Some(backend - slack - 1)),
                Some(backend),
                slack
            )
            .is_err()
        );
        // A shell started an hour earlier is far outside it.
        assert!(
            adopted_start(
                4242,
                UnixProcess::Running(Some(backend - 3600 * SECOND)),
                Some(backend),
                slack
            )
            .is_err()
        );
        // A start time near 0 never wraps around into "later".
        assert!(adopted_start(4242, UnixProcess::Running(Some(u64::MAX)), Some(5), slack).is_ok());
        assert!(
            adopted_start(4242, UnixProcess::Running(Some(0)), Some(slack + 1), slack).is_err()
        );
    }

    #[test]
    fn a_supervisor_pid_must_fit_a_pid_t() {
        assert_eq!(parse_supervisor_pid(Some("4242")), 4242);
        assert_eq!(parse_supervisor_pid(Some(" 4242 ")), 4242);
        assert_eq!(
            parse_supervisor_pid(Some(&i32::MAX.to_string())),
            i32::MAX as u32
        );
        // Above i32::MAX it would be a negative pid_t: kill(-1, 0) succeeds.
        assert_eq!(
            parse_supervisor_pid(Some(&(i32::MAX as u32 + 1).to_string())),
            0
        );
        assert_eq!(parse_supervisor_pid(Some(&u32::MAX.to_string())), 0);
        for none in [
            None,
            Some(""),
            Some("1"),
            Some("0"),
            Some("-5"),
            Some("pid"),
        ] {
            assert_eq!(parse_supervisor_pid(none), 0, "{none:?}");
        }
        assert!(adopt(i32::MAX as u32 + 1).is_err());
        assert!(adopt(u32::MAX).is_err());
    }

    #[test]
    fn the_clock_step_slack_is_two_seconds_on_macos_and_none_on_linux() {
        #[cfg(target_os = "macos")]
        assert_eq!(START_CLOCK_STEP_SLACK, 2_000_000);
        // Linux reads ticks since boot, which never step back.
        #[cfg(not(target_os = "macos"))]
        assert_eq!(START_CLOCK_STEP_SLACK, 0);
    }

    #[test]
    fn adoption_refuses_a_pid_that_is_not_a_live_process() {
        assert!(adopt(0).is_err());
        assert!(adopt(1).is_err());
        // A pid far beyond any live process on a test machine.
        assert!(adopt(u32::MAX - 7).is_err());
        // Never itself: a backend watching its own pid would hold forever.
        assert!(adopt(std::process::id()).is_err());
    }
}
