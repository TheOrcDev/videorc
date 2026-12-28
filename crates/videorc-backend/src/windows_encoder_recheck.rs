//! Asking a GPU encoder again that gave no clear answer.
//!
//! A chip that is busy with a game or an export answers the encoder check too
//! slowly, or has no encoder session left. That says nothing about the
//! encoder, so it must not count for days. Asking again costs seconds, so it
//! is never part of pressing Record or Go Live: those use the last known
//! answer at once. One background loop asks again while no recording or
//! stream starts, runs or ends, and waits longer each time the answer is no
//! better ([`pause_after`]).
//!
//! Pure: `recording.rs` owns the checks and the Windows wiring.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};

/// How often the loop looks for a check that is due.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const LOOK_EVERY: Duration = Duration::from_secs(60);
/// How soon a running check notices that a session starts.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const NOTICE_SESSION_WITHIN: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) enum CheckedEncoder {
    /// The output role's capability label.
    MediaFoundation(&'static str),
    QuickSync,
}

/// One question to one encoder.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct EncoderCheck {
    pub encoder: CheckedEncoder,
    pub adapter_driver: String,
    /// The encoder preference label it was asked under.
    pub preference: String,
    pub ffmpeg_path: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EncoderAnswer {
    /// The encoder works, or it is broken.
    Clear,
    /// Too slow, no session free, or no answer: ask again later.
    Unclear,
}

/// How long to wait after `in_a_row` unclear answers.
pub(crate) fn pause_after(in_a_row: u32) -> Duration {
    Duration::from_secs(match in_a_row {
        0 | 1 => 10 * 60,
        2 => 60 * 60,
        _ => 24 * 60 * 60,
    })
}

#[derive(Debug, Default)]
pub(crate) struct EncoderRechecks {
    /// When each was asked last, and how many unclear answers in a row.
    waiting: HashMap<EncoderCheck, (DateTime<Utc>, u32)>,
}

impl EncoderRechecks {
    /// Notes what the encoder just answered; returns the unclear answers in a
    /// row, 0 after a clear one.
    pub(crate) fn note(
        &mut self,
        check: &EncoderCheck,
        answer: EncoderAnswer,
        now: DateTime<Utc>,
    ) -> u32 {
        if answer == EncoderAnswer::Clear {
            self.waiting.remove(check);
            return 0;
        }
        let (asked_at, in_a_row) = self.waiting.entry(check.clone()).or_insert((now, 0));
        *asked_at = now;
        *in_a_row = in_a_row.saturating_add(1);
        *in_a_row
    }

    /// Goes on with a check an earlier app run left waiting.
    pub(crate) fn resume(&mut self, check: EncoderCheck, asked_at: DateTime<Utc>, in_a_row: u32) {
        self.waiting.insert(check, (asked_at, in_a_row));
    }

    /// After a finished check: when it noted nothing of its own (the thread
    /// panicked, FFmpeg refused the copy), it counts as unclear. Every
    /// finished check so waits for its next pause, and none is asked again
    /// each time the loop looks.
    pub(crate) fn note_if_still_due(&mut self, check: &EncoderCheck, now: DateTime<Utc>) {
        if self.next_due(now, |due| due == check).is_some() {
            self.note(check, EncoderAnswer::Unclear, now);
        }
    }

    /// The check that waits longest past its pause, among those `applies` to
    /// this PC and setting now. A stamp in the future (the clock was set
    /// back) is due.
    pub(crate) fn next_due(
        &self,
        now: DateTime<Utc>,
        applies: impl Fn(&EncoderCheck) -> bool,
    ) -> Option<EncoderCheck> {
        self.waiting
            .iter()
            .filter(|(check, (asked_at, in_a_row))| {
                let still_pausing = now
                    .signed_duration_since(*asked_at)
                    .to_std()
                    .is_ok_and(|waited| waited < pause_after(*in_a_row));
                applies(check) && !still_pausing
            })
            .min_by_key(|(_, (asked_at, _))| *asked_at)
            .map(|(check, _)| check.clone())
    }
}

/// Runs `ask` while `idle` holds. `None` when it did not hold, or stopped
/// holding before the answer came: then `ask` is dropped and `stop` is set,
/// for the part of it that runs on a thread of its own.
pub(crate) async fn ask_while_idle<T, Idle: Future<Output = bool>>(
    idle: impl Fn() -> Idle,
    stop: &AtomicBool,
    ask: impl Future<Output = T>,
) -> Option<T> {
    if !idle().await {
        return None;
    }
    let mut ask = std::pin::pin!(ask);
    loop {
        tokio::select! {
            answer = &mut ask => return Some(answer),
            () = tokio::time::sleep(NOTICE_SESSION_WITHIN) => {
                if !idle().await {
                    stop.store(true, Ordering::Release);
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn check(height: u32) -> EncoderCheck {
        EncoderCheck {
            encoder: CheckedEncoder::MediaFoundation("shared"),
            adapter_driver: "driver-a".into(),
            preference: "auto".into(),
            ffmpeg_path: "ffmpeg".into(),
            width: height * 16 / 9,
            height,
            fps: 30,
            bitrate_kbps: 6_000,
        }
    }

    #[test]
    fn an_encoder_that_stays_slow_is_asked_less_and_less_until_a_clear_answer() {
        let mut rechecks = EncoderRechecks::default();
        let any = |_: &EncoderCheck| true;
        let (minute, hour) = (chrono::Duration::minutes(1), chrono::Duration::hours(1));
        let mut now = Utc::now();
        assert_eq!(rechecks.next_due(now, any), None);
        for (in_a_row, pause) in [(1, minute * 10), (2, hour), (3, hour * 24), (4, hour * 24)] {
            assert_eq!(
                rechecks.note(&check(1080), EncoderAnswer::Unclear, now),
                in_a_row
            );
            let just_before = now + pause - chrono::Duration::seconds(1);
            assert_eq!(rechecks.next_due(just_before, any), None, "{in_a_row}");
            now += pause;
            assert_eq!(rechecks.next_due(now, any), Some(check(1080)), "{in_a_row}");
        }
        // A clear answer ends it, and the next slow one starts from ten minutes.
        assert_eq!(rechecks.note(&check(1080), EncoderAnswer::Clear, now), 0);
        assert_eq!(rechecks.next_due(now + hour * 48, any), None);
        assert_eq!(rechecks.note(&check(1080), EncoderAnswer::Unclear, now), 1);
        assert!(rechecks.next_due(now + minute * 10, any).is_some());
    }

    #[test]
    fn a_waiting_check_goes_on_where_the_last_app_run_left_it() {
        let mut rechecks = EncoderRechecks::default();
        let any = |_: &EncoderCheck| true;
        let now = Utc::now();
        let hour = chrono::Duration::hours(1);
        rechecks.resume(check(1080), now - hour * 2, 3);
        assert_eq!(rechecks.next_due(now, any), None, "a day, not ten minutes");
        assert_eq!(rechecks.next_due(now + hour * 22, any), Some(check(1080)));
        // Another graphics driver or encoder setting is not asked about it.
        assert_eq!(rechecks.next_due(now + hour * 22, |_| false), None);
        // The clock was set back: asked, never silent for good.
        assert!(rechecks.next_due(now - hour * 5, any).is_some());
        assert_eq!(rechecks.note(&check(1080), EncoderAnswer::Unclear, now), 4);
    }

    #[test]
    fn a_check_that_noted_nothing_still_waits_for_its_next_pause() {
        let mut rechecks = EncoderRechecks::default();
        let any = |_: &EncoderCheck| true;
        let now = Utc::now();
        let hour = chrono::Duration::hours(1);
        rechecks.note(&check(1080), EncoderAnswer::Unclear, now - hour);
        rechecks.note_if_still_due(&check(1080), now);
        assert_eq!(rechecks.next_due(now, any), None, "asked every minute");
        assert_eq!(rechecks.next_due(now + hour, any), Some(check(1080)));
        // One that did note its answer is left alone.
        rechecks.note(&check(1080), EncoderAnswer::Clear, now + hour);
        rechecks.note_if_still_due(&check(1080), now + hour);
        assert_eq!(rechecks.next_due(now + hour * 48, any), None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_encoder_is_never_asked_beside_a_session_and_stops_when_one_starts() {
        let asked = Cell::new(false);
        let slow_check = async || {
            asked.set(true);
            tokio::time::sleep(Duration::from_secs(20)).await;
            "answer"
        };

        let stop = AtomicBool::new(false);
        assert_eq!(
            ask_while_idle(|| async { false }, &stop, slow_check()).await,
            None
        );
        assert!(!asked.get(), "asked beside a session");

        // Record is pressed a second in: the check ends at once.
        let started = tokio::time::Instant::now();
        let idle = || async { started.elapsed() < Duration::from_secs(1) };
        assert_eq!(ask_while_idle(idle, &stop, slow_check()).await, None);
        assert!(asked.get());
        assert!(stop.load(Ordering::Acquire), "the encoder thread goes on");
        assert!(started.elapsed() <= Duration::from_secs(1) + NOTICE_SESSION_WITHIN);

        let stop = AtomicBool::new(false);
        let answer = ask_while_idle(|| async { true }, &stop, slow_check()).await;
        assert_eq!(answer, Some("answer"));
        assert!(!stop.load(Ordering::Acquire));
    }
}
