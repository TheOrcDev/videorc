//! When a take on the Windows graphics chip may restart its chip session.
//!
//! The monitor makes the restart, and each encoder writer decides whether to
//! wait for it. They notice one failure at different moments, so they ask one
//! shared ledger, and the first answer about a failed generation is the answer
//! for everyone. With a rule each, one could give up while another restarts.

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A restart that ran this long without a failure gives the right to another.
pub(crate) const GOOD_FOR: Duration = Duration::from_secs(60);
/// A broken driver must end a take at some point, not stutter for ever.
pub(crate) const RESTARTS_PER_TAKE: u8 = 5;
/// How long a restart asks for a free encoder. The writers wait eight seconds
/// for the whole restart.
pub(crate) const BUSY_ENCODER_LIMIT: Duration = Duration::from_secs(5);
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(250);

/// What stopped the chip session, if anything did: the chip is gone, the
/// drawing stopped, or an encoder died. A dead encoder alone looks healthy
/// from everywhere else: the chip still draws, and only its output ends.
pub(crate) fn chip_failure(
    device_loss_code: Option<i32>,
    drawing: Option<&str>,
    encoder: Option<&str>,
) -> Option<String> {
    drawing.or(encoder).map(str::to_string).or_else(|| {
        device_loss_code.map(|code| format!("the graphics chip was lost ({code:#010x})"))
    })
}

/// Asks again for an encoder while the chip has none free: the check that runs
/// in a session's first seconds holds one for a moment.
pub(crate) fn once_an_encoder_is_free<T, E: std::fmt::Display>(
    limit: Duration,
    stopped: impl Fn() -> bool,
    mut create: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    let deadline = Instant::now() + limit;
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
    fn a_dead_encoder_is_a_chip_failure_while_the_chip_still_draws() {
        assert_eq!(chip_failure(None, None, None), None);
        for (code, drawing, encoder, told) in [
            (None, None, Some("the Record encoder"), "the Record encoder"),
            (
                None,
                Some("composition stopped"),
                None,
                "composition stopped",
            ),
            (Some(-2005270523), None, None, "0x887a0005"),
        ] {
            let failure = chip_failure(code, drawing, encoder).expect("a failure");
            assert!(failure.contains(told), "{failure}");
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
            once_an_encoder_is_free(30 * SECOND, running, free_later),
            Ok(1)
        );
        assert_eq!(asked.get(), 3);
        // Another fault, no time left, or Stop: the first answer counts.
        let broken = answers(&[Err("HRESULT=0x80004005"), Ok(1)]);
        assert!(once_an_encoder_is_free(30 * SECOND, running, broken).is_err());
        assert_eq!(asked.get(), 1);
        let first_start = answers(&[Err(FULL), Ok(1)]);
        assert!(once_an_encoder_is_free(Duration::ZERO, running, first_start).is_err());
        assert_eq!(asked.get(), 1);
        let stopped = answers(&[Err(FULL), Ok(1)]);
        assert!(once_an_encoder_is_free(30 * SECOND, || true, stopped).is_err());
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
