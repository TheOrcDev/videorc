//! When a take on the Windows graphics chip may restart its chip session.
//!
//! The monitor alone decides about a failed generation and restarts it. The
//! encoder writers only wait, and they and the monitor share one ledger: a
//! writer that gives up writes that down, so no restart is installed for an
//! output that has already ended, and none ends while its restart succeeds.

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A restart that ran this long without a failure gives the right to another.
pub(crate) const GOOD_FOR: Duration = Duration::from_secs(60);
/// A broken driver must end a take at some point, not stutter for ever.
pub(crate) const RESTARTS_PER_TAKE: u8 = 5;
/// How long one restart asks for free encoders, all of them together.
pub(crate) const BUSY_ENCODER_LIMIT: Duration = Duration::from_secs(5);
/// How long a writer that gets only errors waits for the monitor to notice. A
/// silent chip takes it three questions of two seconds.
const NOTICE_LIMIT: Duration = Duration::from_secs(8);
/// How long the writers wait for a restart once it runs. Its slowest steps, on
/// a chip that hangs: ending the old session 3 s, the encoders 9 s, the first
/// pictures 4 s, the Preview 4 s.
const RESTART_LIMIT: Duration = Duration::from_secs(20);
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(250);

/// What stopped a chip session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChipFailure {
    /// The chip is gone, silent, or draws no more: every output ends.
    Session(String),
    /// One encoder died. It looks healthy from everywhere else: the chip
    /// still draws, and only this encoder's output ends.
    Encoder(String),
}

impl std::fmt::Display for ChipFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Session(why) | Self::Encoder(why)) = self;
        formatter.write_str(why)
    }
}

pub(crate) fn chip_failure(
    device_loss_code: Option<i32>,
    drawing: Option<&str>,
    encoder: Option<&str>,
) -> Option<ChipFailure> {
    drawing
        .map(str::to_string)
        .or_else(|| {
            device_loss_code.map(|code| format!("the graphics chip was lost ({code:#010x})"))
        })
        .map(ChipFailure::Session)
        .or_else(|| encoder.map(|why| ChipFailure::Encoder(why.to_string())))
}

/// Asks again for an encoder while the chip has none free: the check that runs
/// in a session's first seconds holds one for a moment.
pub(crate) fn once_an_encoder_is_free<T, E: std::fmt::Display>(
    deadline: Instant,
    stopped: impl Fn() -> bool,
    mut create: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    loop {
        match create() {
            Err(error)
                if names_encoder_limit(&error.to_string())
                    && !stopped()
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(ASK_AGAIN_AFTER);
            }
            answer => return answer,
        }
    }
}

/// `MF_E_UNSUPPORTED_D3D_TYPE`, which NVIDIA's encoder answers past its limit
/// of encoders at once.
pub(crate) fn names_encoder_limit(error: &str) -> bool {
    error.to_ascii_uppercase().contains("0XC00D6D76")
}

/// Failures a debug build can bring about, to see the restart work:
/// `VIDEORC_TEST_D3D11_FAIL=<what>@<second>` with `device`, `device-twice`,
/// `drawing`, `encoder-record`, `encoder-stream` or `restart-fails`. The
/// seconds count from the start of the chip session that fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Provoked {
    Device,
    Drawing,
    RecordEncoder,
    StreamEncoder,
    Restart,
}

#[cfg(not(debug_assertions))]
pub(crate) const fn provoked(_what: Provoked, _running_for: Duration) -> bool {
    false
}

#[cfg(debug_assertions)]
pub(crate) fn provoked(what: Provoked, running_for: Duration) -> bool {
    static STEPS: std::sync::OnceLock<Mutex<Vec<(Provoked, Duration)>>> =
        std::sync::OnceLock::new();
    let steps = STEPS.get_or_init(|| {
        let asked = std::env::var("VIDEORC_TEST_D3D11_FAIL").unwrap_or_default();
        Mutex::new(provoked_steps(&asked).unwrap_or_default())
    });
    let mut steps = steps
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let due = provoked_step_is_due(&mut steps, what, running_for);
    if due {
        tracing::warn!(?what, "A graphics chip failure was asked for");
    }
    due
}

#[cfg(debug_assertions)]
fn provoked_steps(asked: &str) -> Option<Vec<(Provoked, Duration)>> {
    let (what, second) = asked.split_once('@')?;
    let at = Duration::from_secs(second.parse().ok()?);
    Some(match what {
        "device" => vec![(Provoked::Device, at)],
        "device-twice" => vec![(Provoked::Device, at); 2],
        "drawing" => vec![(Provoked::Drawing, at)],
        "encoder-record" => vec![(Provoked::RecordEncoder, at)],
        "encoder-stream" => vec![(Provoked::StreamEncoder, at)],
        "restart-fails" => vec![(Provoked::Device, at), (Provoked::Restart, Duration::ZERO)],
        _ => return None,
    })
}

#[cfg(debug_assertions)]
fn provoked_step_is_due(
    steps: &mut Vec<(Provoked, Duration)>,
    what: Provoked,
    running_for: Duration,
) -> bool {
    let due = steps
        .first()
        .is_some_and(|(next, at)| *next == what && running_for >= *at);
    if due {
        steps.remove(0);
    }
    due
}

/// Waits for a thread that was told to end, but not for ever: a call into a
/// driver that hangs never comes back. `None` leaves the thread behind.
pub(crate) fn join_within<T>(
    thread: JoinHandle<T>,
    limit: Duration,
) -> Option<std::thread::Result<T>> {
    let deadline = Instant::now() + limit;
    while !thread.is_finished() {
        if Instant::now() >= deadline {
            tracing::warn!(
                thread = thread.thread().name().unwrap_or("unnamed"),
                limit_ms = limit.as_millis() as u64,
                "A graphics chip thread did not end in time and is left behind"
            );
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Some(thread.join())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartRefusal {
    /// The session failed again too soon after its last restart.
    FailedAgain,
    /// The take has used all its restarts.
    TooMany,
    /// A restart was tried and did not work.
    RestartFailed,
    /// A writer waited as long as it could.
    TooLate,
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
            Self::TooLate => formatter.write_str("no restart came in time"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Restarting { since: Instant },
    Restarted,
    Refused(RestartRefusal),
}

#[derive(Debug, Default)]
struct Ledger {
    restarts: u8,
    running_since: Option<Instant>,
    /// The newest failed generation and what became of it.
    decided: Option<(u64, Decision)>,
}

impl Ledger {
    fn decision(&self, generation: u64) -> Option<Decision> {
        self.decided
            .filter(|(decided, _)| *decided == generation)
            .map(|(_, decision)| decision)
    }

    fn refuse(&mut self, generation: u64, refusal: RestartRefusal) -> RestartRefusal {
        self.decided = Some((generation, Decision::Refused(refusal)));
        refusal
    }
}

/// One per take, shared by its monitor and its writers.
#[derive(Debug, Clone, Default)]
pub(crate) struct RestartLedger(Arc<Mutex<Ledger>>);

impl RestartLedger {
    /// The monitor: `generation` failed and a restart begins, if it may.
    pub(crate) fn begin(&self, generation: u64, now: Instant) -> Result<(), RestartRefusal> {
        let mut ledger = self.lock();
        if let Some(Decision::Refused(refusal)) = ledger.decision(generation) {
            return Err(refusal);
        }
        if ledger.restarts >= RESTARTS_PER_TAKE {
            return Err(ledger.refuse(generation, RestartRefusal::TooMany));
        }
        if ledger
            .running_since
            .is_some_and(|since| now.saturating_duration_since(since) < GOOD_FOR)
        {
            return Err(ledger.refuse(generation, RestartRefusal::FailedAgain));
        }
        ledger.decided = Some((generation, Decision::Restarting { since: now }));
        Ok(())
    }

    /// The monitor: the successor of `failed_generation` works. Asked before
    /// any writer gets it, so a writer finds the count and the clock right if
    /// the successor fails at once. Refused when a writer gave up meanwhile.
    pub(crate) fn restarted(
        &self,
        failed_generation: u64,
        now: Instant,
    ) -> Result<(), RestartRefusal> {
        let mut ledger = self.lock();
        match ledger.decision(failed_generation) {
            Some(Decision::Restarting { .. }) => {
                ledger.restarts = ledger.restarts.saturating_add(1);
                ledger.running_since = Some(now);
                ledger.decided = Some((failed_generation, Decision::Restarted));
                Ok(())
            }
            Some(Decision::Refused(refusal)) => Err(refusal),
            Some(Decision::Restarted) | None => Err(RestartRefusal::RestartFailed),
        }
    }

    /// The monitor: no restart of `failed_generation` comes any more. The
    /// first reason stays.
    pub(crate) fn failed(&self, failed_generation: u64) {
        let mut ledger = self.lock();
        if !matches!(
            ledger.decision(failed_generation),
            Some(Decision::Refused(_))
        ) {
            ledger.refuse(failed_generation, RestartRefusal::RestartFailed);
        }
    }

    /// A writer that has had only errors from `generation` since
    /// `waiting_since`: is a successor worth waiting for? One slow answer of
    /// the chip decides nothing here; the next good one ends the wait.
    pub(crate) fn wait(
        &self,
        generation: u64,
        waiting_since: Instant,
        now: Instant,
    ) -> Result<(), RestartRefusal> {
        let mut ledger = self.lock();
        let late = match ledger.decision(generation) {
            Some(Decision::Refused(refusal)) => return Err(refusal),
            Some(Decision::Restarted) => false,
            Some(Decision::Restarting { since }) => {
                now.saturating_duration_since(since) >= RESTART_LIMIT
            }
            // A newer generation failed already, so this one has a successor.
            None if ledger
                .decided
                .is_some_and(|(newest, _)| newest > generation) =>
            {
                false
            }
            None => now.saturating_duration_since(waiting_since) >= NOTICE_LIMIT,
        };
        if late {
            return Err(ledger.refuse(generation, RestartRefusal::TooLate));
        }
        Ok(())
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

    /// A take whose generation `failed` was restarted at `at`.
    fn restarted(failed: u64, at: Instant) -> RestartLedger {
        let ledger = RestartLedger::default();
        ledger.begin(failed, at).unwrap();
        ledger.restarted(failed, at).unwrap();
        ledger
    }

    #[test]
    fn the_first_failure_may_restart_whenever_it_comes() {
        let start = Instant::now();
        assert_eq!(RestartLedger::default().begin(7, start), Ok(()));
        let hours_later = start + 3 * 3600 * SECOND;
        assert_eq!(RestartLedger::default().begin(7, hours_later), Ok(()));
    }

    #[test]
    fn another_restart_needs_sixty_good_seconds() {
        let start = Instant::now();
        let refused = Err(RestartRefusal::FailedAgain);
        for (ran, answer) in [
            (Duration::ZERO, refused),
            (GOOD_FOR - Duration::from_millis(1), refused),
            (GOOD_FOR, Ok(())),
        ] {
            let ledger = restarted(7, start);
            assert_eq!(ledger.begin(8, start + ran), answer, "{ran:?}");
            assert_eq!(ledger.wait(8, start + ran, start + ran), answer, "{ran:?}");
        }
    }

    #[test]
    fn a_take_restarts_five_times_and_no_more() {
        let ledger = RestartLedger::default();
        let mut now = Instant::now();
        for generation in 1..=u64::from(RESTARTS_PER_TAKE) {
            assert_eq!(ledger.begin(generation, now), Ok(()));
            assert_eq!(ledger.restarted(generation, now), Ok(()));
            now += 10 * GOOD_FOR;
        }
        assert_eq!(
            ledger.begin(6, now),
            Err(RestartRefusal::TooMany),
            "however well the last one ran"
        );
    }

    #[test]
    fn a_writers_slow_moment_decides_nothing() {
        let start = Instant::now();
        let ledger = restarted(7, start);
        // One late answer, seconds after a restart: the writer waits on.
        assert_eq!(ledger.wait(8, start + SECOND, start + 3 * SECOND), Ok(()));
        // The chip was fine. When it fails for real much later, it restarts.
        assert_eq!(ledger.begin(8, start + 2 * GOOD_FOR), Ok(()));
    }

    #[test]
    fn a_writer_that_gave_up_gets_no_restart_any_more() {
        let start = Instant::now();
        let late = Err(RestartRefusal::TooLate);
        // Nobody noticed the failure.
        let ledger = RestartLedger::default();
        let almost = start + NOTICE_LIMIT - Duration::from_millis(1);
        assert_eq!(ledger.wait(7, start, almost), Ok(()));
        assert_eq!(ledger.wait(7, start, start + NOTICE_LIMIT), late);
        assert_eq!(ledger.begin(7, start + NOTICE_LIMIT), late);
        // The restart took too long. Its own clock counts, not the writer's.
        let ledger = RestartLedger::default();
        let begun = start + 7 * SECOND;
        assert_eq!(ledger.begin(7, begun), Ok(()));
        let almost = begun + RESTART_LIMIT - Duration::from_millis(1);
        assert_eq!(ledger.wait(7, start, almost), Ok(()));
        assert_eq!(ledger.wait(7, start, begun + RESTART_LIMIT), late);
        assert_eq!(ledger.restarted(7, begun + RESTART_LIMIT), late);
        // And the other output's writer hears the same.
        assert_eq!(ledger.wait(7, begun, begun), late);
    }

    #[test]
    fn a_successor_that_works_is_waited_for_and_one_that_failed_is_not() {
        let start = Instant::now();
        let later = start + 2 * RESTART_LIMIT;
        let ledger = restarted(7, start);
        assert_eq!(ledger.wait(7, start, later), Ok(()), "it is on its way");
        assert_eq!(ledger.wait(6, start, later), Ok(()), "a slow writer");
        ledger.failed(7);
        let failed = Err(RestartRefusal::RestartFailed);
        assert_eq!(ledger.wait(7, start, start), failed, "it never arrived");

        // The successor fails before its writers have even seen it.
        let ledger = restarted(7, start);
        let refused = Err(RestartRefusal::FailedAgain);
        assert_eq!(ledger.begin(8, start), refused);
        ledger.failed(8);
        assert_eq!(ledger.wait(8, start, start), refused, "the first reason");
    }

    #[test]
    fn a_dead_encoder_is_a_chip_failure_while_the_chip_still_draws() {
        assert_eq!(chip_failure(None, None, None), None);
        let dead = Some("the Record encoder");
        let Some(ChipFailure::Encoder(why)) = chip_failure(None, None, dead) else {
            panic!("only an encoder died");
        };
        assert_eq!(why, "the Record encoder");
        for (code, drawing, told) in [
            (None, Some("composition stopped"), "composition stopped"),
            (Some(-2005270523), None, "0x887a0005"),
        ] {
            let failure = chip_failure(code, drawing, dead).expect("a failure");
            assert!(matches!(failure, ChipFailure::Session(_)), "{failure}");
            assert!(failure.to_string().contains(told), "{failure}");
        }
    }

    #[test]
    fn a_restart_asks_again_only_while_no_encoder_is_free() {
        const FULL: &str = "no encoder: HRESULT=0xC00D6D76";
        let asked = std::cell::Cell::new(0);
        let answers = |answers: &'static [Result<u8, &'static str>]| {
            asked.set(0);
            let asked = &asked;
            move || {
                asked.set(asked.get() + 1);
                answers[(asked.get() - 1).min(answers.len() - 1)]
            }
        };
        let running = || false;
        let free_later = answers(&[Err(FULL), Err(FULL), Ok(1)]);
        assert_eq!(
            once_an_encoder_is_free(Instant::now() + 30 * SECOND, running, free_later),
            Ok(1)
        );
        assert_eq!(asked.get(), 3);
        // Another fault, no time left, or Stop: the first answer counts.
        let broken = answers(&[Err("HRESULT=0x80004005"), Ok(1)]);
        assert!(once_an_encoder_is_free(Instant::now() + 30 * SECOND, running, broken).is_err());
        assert_eq!(asked.get(), 1);
        let first_start = answers(&[Err(FULL), Ok(1)]);
        assert!(once_an_encoder_is_free(Instant::now(), running, first_start).is_err());
        assert_eq!(asked.get(), 1);
        let stopped = answers(&[Err(FULL), Ok(1)]);
        assert!(once_an_encoder_is_free(Instant::now() + 30 * SECOND, || true, stopped).is_err());
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn a_failure_that_was_asked_for_comes_once_and_in_order() {
        assert_eq!(provoked_steps(""), None);
        assert_eq!(provoked_steps("device@soon"), None);
        assert_eq!(provoked_steps("everything@5"), None);
        let mut steps = provoked_steps("restart-fails@5").expect("steps");
        let mut due = |what, second| provoked_step_is_due(&mut steps, what, second * SECOND);
        assert!(!due(Provoked::Restart, 9), "the chip fails first");
        assert!(!due(Provoked::Device, 4));
        assert!(due(Provoked::Device, 5));
        assert!(!due(Provoked::Device, 6), "once");
        assert!(due(Provoked::Restart, 0));
        assert_eq!(
            provoked_steps("device-twice@70").map(|steps| steps.len()),
            Some(2)
        );
    }

    #[test]
    fn a_thread_that_hangs_is_left_behind() {
        let ended = std::thread::spawn(|| 7);
        assert_eq!(join_within(ended, 10 * SECOND).unwrap().unwrap(), 7);

        let (wake, asleep) = std::sync::mpsc::channel::<()>();
        let hung = std::thread::spawn(move || asleep.recv().is_err());
        let asked_at = Instant::now();
        assert!(join_within(hung, Duration::from_millis(50)).is_none());
        assert!(asked_at.elapsed() < 5 * SECOND);
        drop(wake);
    }
}
