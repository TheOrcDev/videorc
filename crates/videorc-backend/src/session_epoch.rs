//! The start a recording's picture and sound share, and the sleeps cut from
//! both.
//!
//! A sleep of up to five minutes stays in the recording as a still, silent
//! stretch (#3633). FFmpeg can't work through a longer one in time: it takes no
//! pictures while it encodes the silence, and a picture that waits two seconds
//! for the pipe ends the take. FFmpeg closes such a gap in the picture on its
//! own, and the sound then trailed by the whole sleep and never came back
//! (#3632). So a longer sleep is cut here, by the same amount from the picture
//! and from the sound.

use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// A sleep longer than this is cut. Just under the gap FFmpeg still keeps
/// (`BRIDGE_KEPT_GAP_SECONDS`), so that FFmpeg never closes one of its own.
pub(crate) const SLEEP_CUT_AFTER: Duration = Duration::from_secs(295);

/// The take's epoch: its first picture's instant, set once.
#[derive(Debug)]
pub(crate) struct SessionEpoch {
    at: OnceLock<Instant>,
    cut_after: Duration,
    sleeps: Mutex<Sleeps>,
}

#[derive(Debug, Default)]
struct Sleeps {
    /// When a writer of this take last ran.
    last_look: Option<Instant>,
    /// A picture writer that can leave a stretch out runs.
    picture_cuts: bool,
    /// A picture writer runs that stamps its pictures with the clock.
    picture_keeps: bool,
    cuts: Vec<Cut>,
}

/// A sleep that is not in the recording.
#[derive(Debug, Clone, Copy)]
struct Cut {
    from: Instant,
    slept: Duration,
}

impl Default for SessionEpoch {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionEpoch {
    pub(crate) fn new() -> Self {
        Self {
            at: OnceLock::new(),
            cut_after: SLEEP_CUT_AFTER,
            sleeps: Mutex::default(),
        }
    }

    /// For a test that can't sleep for minutes.
    #[cfg(test)]
    pub(crate) fn cutting_after(cut_after: Duration) -> Self {
        Self {
            cut_after,
            ..Self::new()
        }
    }

    pub(crate) fn get(&self) -> Option<&Instant> {
        self.at.get()
    }

    pub(crate) fn set(&self, at: Instant) -> Result<(), Instant> {
        self.at.set(at)
    }

    /// A picture writer that leaves out every cut ([`PictureCuts`]) joined.
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn join_picture(&self) {
        self.sleeps().picture_cuts = true;
    }

    /// A picture writer joined whose pictures keep the clock's time: FFmpeg
    /// fills its gaps, so cutting the sound would part the two.
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn keep_sleeps(&self) {
        self.sleeps().picture_keeps = true;
    }

    /// Every writer looks before it places anything in time. The first look
    /// after a long sleep records the cut, so all of them use the same one.
    pub(crate) fn look(&self, now: Instant) {
        let mut sleeps = self.sleeps();
        let Some(last) = sleeps.last_look.replace(now) else {
            return;
        };
        sleeps.last_look = Some(last.max(now));
        let gap = now.saturating_duration_since(last);
        if gap > self.cut_after && sleeps.picture_cuts && !sleeps.picture_keeps {
            sleeps.cuts.push(Cut {
                from: last,
                slept: gap,
            });
            tracing::info!(
                slept_s = gap.as_secs(),
                "This computer slept during the recording; that time is cut from its picture and sound."
            );
        }
    }

    /// The cut with this number, once it is recorded.
    pub(crate) fn cut(&self, index: usize) -> Option<Duration> {
        self.sleeps().cuts.get(index).map(|cut| cut.slept)
    }

    /// How far into the take's files `at` is: the time since its start without
    /// the sleeps that were cut.
    pub(crate) fn file_time(&self, at: Instant) -> Option<Duration> {
        let start = *self.at.get()?;
        let cut = self
            .sleeps()
            .cuts
            .iter()
            .map(|cut| at.saturating_duration_since(cut.from).min(cut.slept))
            .sum();
        Some(at.saturating_duration_since(start).saturating_sub(cut))
    }

    /// The instant that is `file_time` into the take's files, the other way
    /// round from [`Self::file_time`].
    pub(crate) fn instant_at(&self, file_time: Duration) -> Option<Instant> {
        let mut at = *self.at.get()? + file_time;
        for cut in &self.sleeps().cuts {
            if at > cut.from {
                at += cut.slept;
            }
        }
        Some(at)
    }

    fn sleeps(&self) -> MutexGuard<'_, Sleeps> {
        self.sleeps.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// A picture further than this from the one before it is on the other side of a
/// sleep, or of a part of it.
#[cfg(any(target_os = "windows", test))]
const CUT_JUMP_100NS: i64 = 1_000_000;

/// One picture writer's place among the cuts.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug)]
pub(crate) struct PictureCuts {
    epoch: std::sync::Arc<SessionEpoch>,
    /// How many of the take's cuts this writer has taken on.
    seen: usize,
    /// What is left of them to take out.
    owed_100ns: i64,
    cut_100ns: i64,
    last_scheduled: Option<i64>,
    last_written: Option<i64>,
}

#[cfg(any(target_os = "windows", test))]
impl PictureCuts {
    pub(crate) fn join(epoch: std::sync::Arc<SessionEpoch>) -> Self {
        epoch.join_picture();
        Self {
            epoch,
            seen: 0,
            owed_100ns: 0,
            cut_100ns: 0,
            last_scheduled: None,
            last_written: None,
        }
    }

    /// The time the picture scheduled at `pts_100ns` gets in the file.
    ///
    /// Pictures from before a sleep can still come out of the encoder after it,
    /// so a cut waits for a picture whose own schedule jumps. The D3D11 writer
    /// runs through the ticks it slept through one by one, and a picture that
    /// arrives meanwhile is stamped with a time within the sleep: each of those
    /// jumps takes out its own part.
    pub(crate) fn place(&mut self, pts_100ns: i64, now: Instant) -> i64 {
        self.epoch.look(now);
        while let Some(cut) = self.epoch.cut(self.seen) {
            let cut = i64::try_from(cut.as_nanos() / 100).unwrap_or(i64::MAX);
            self.owed_100ns = self.owed_100ns.saturating_add(cut);
            self.seen += 1;
        }
        let jump = pts_100ns.saturating_sub(self.last_scheduled.unwrap_or(pts_100ns));
        if self.owed_100ns > 0 && jump > CUT_JUMP_100NS {
            let left = self.owed_100ns.saturating_sub(jump);
            // The last part goes as a whole, so that in the end exactly what
            // was cut from the sound is missing here.
            let left = if left < 10 * CUT_JUMP_100NS { 0 } else { left };
            self.cut_100ns = self.cut_100ns.saturating_add(self.owed_100ns - left);
            self.owed_100ns = left;
        }
        self.last_scheduled = Some(pts_100ns);
        let placed = pts_100ns.saturating_sub(self.cut_100ns);
        // Only after a cut: what the encoder says is otherwise left alone.
        let placed = match self.last_written {
            // One 90 kHz step is the smallest MPEG-TS can tell apart.
            Some(last) if self.cut_100ns > 0 => placed.max(last + 112),
            _ => placed,
        };
        self.last_written = Some(placed);
        placed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const SECOND: i64 = 10_000_000;

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn a_long_sleep_is_cut_once_and_by_the_same_amount_for_everyone() {
        let start = Instant::now();
        let epoch = Arc::new(SessionEpoch::new());
        let mut record = PictureCuts::join(epoch.clone());
        let mut stream = PictureCuts::join(epoch.clone());
        assert_eq!(record.place(0, start), 0);
        assert_eq!(stream.place(0, start), 0);
        let last = 10 * SECOND - 333_333;
        assert_eq!(record.place(last, start + secs(10)), last);
        // Asleep for 600 s. The sound looks first.
        epoch.look(start + secs(610));
        assert_eq!(epoch.cut(0), Some(secs(600)));
        // A picture the encoder still held from before the sleep.
        let awake = start + secs(611);
        assert_eq!(record.place(10 * SECOND, awake), 10 * SECOND);
        assert_eq!(record.place(611 * SECOND, awake), 11 * SECOND);
        // The other writer runs later and still gets the same cut.
        assert_eq!(stream.place(612 * SECOND, start + secs(612)), 12 * SECOND);
        assert_eq!(record.place(613 * SECOND, start + secs(613)), 13 * SECOND);
        assert_eq!(epoch.cut(1), None);
    }

    #[test]
    fn the_picture_looks_first_and_two_sleeps_add_up() {
        let start = Instant::now();
        let epoch = Arc::new(SessionEpoch::new());
        let mut picture = PictureCuts::join(epoch.clone());
        picture.place(SECOND, start + secs(1));
        assert_eq!(picture.place(401 * SECOND, start + secs(401)), SECOND + 112);
        assert_eq!(epoch.cut(0), Some(secs(400)));
        assert_eq!(picture.place(402 * SECOND, start + secs(402)), 2 * SECOND);
        // One long wait over both sleeps of a writer that had nothing to write.
        epoch.look(start + secs(403));
        epoch.look(start + secs(903));
        epoch.look(start + secs(904));
        epoch.look(start + secs(1404));
        assert_eq!(picture.place(1405 * SECOND, start + secs(1405)), 5 * SECOND);
    }

    #[test]
    fn a_picture_stamped_within_the_sleep_takes_out_its_part_of_it() {
        let start = Instant::now();
        let epoch = Arc::new(SessionEpoch::new());
        let mut picture = PictureCuts::join(epoch.clone());
        assert_eq!(picture.place(15 * SECOND, start), 15 * SECOND);
        // Asleep for 330 s; the writer is still working through the ticks.
        let awake = start + secs(330);
        assert_eq!(picture.place(71 * SECOND, awake), 15 * SECOND + 112);
        assert_eq!(picture.place(200 * SECOND, awake), 15 * SECOND + 224);
        // And there it is: exactly the sleep is gone.
        assert_eq!(picture.place(346 * SECOND, start + secs(331)), 16 * SECOND);
        assert_eq!(picture.place(348 * SECOND, start + secs(333)), 18 * SECOND);
    }

    #[test]
    fn a_files_time_leaves_out_every_sleep_that_was_cut() {
        let start = Instant::now();
        let epoch = Arc::new(SessionEpoch::new());
        assert_eq!(epoch.file_time(start), None);
        assert_eq!(epoch.instant_at(secs(1)), None);
        epoch.set(start).unwrap();
        epoch.join_picture();
        for at in [0, 10, 610, 620, 1_020, 1_030] {
            epoch.look(start + secs(at));
        }
        // On the clock, and in the file: asleep from 10 to 610 and from 620 to
        // 1,020 seconds.
        for (at, file) in [(5, 5), (10, 10), (615, 15), (620, 20), (1_025, 25)] {
            assert_eq!(epoch.file_time(start + secs(at)), Some(secs(file)));
            assert_eq!(epoch.instant_at(secs(file)), Some(start + secs(at)));
        }
        // Nothing of a sleep is in the file.
        assert_eq!(epoch.file_time(start + secs(300)), Some(secs(10)));
    }

    #[test]
    fn a_short_sleep_and_a_picture_on_the_clock_keep_real_time() {
        let start = Instant::now();
        let epoch = Arc::new(SessionEpoch::new());
        let mut picture = PictureCuts::join(epoch.clone());
        picture.place(0, start);
        assert_eq!(picture.place(290 * SECOND, start + secs(290)), 290 * SECOND);
        assert_eq!(epoch.cut(0), None);

        epoch.keep_sleeps();
        epoch.look(start + secs(900));
        assert_eq!(epoch.cut(0), None);

        // No picture that can be cut: FFmpeg is left to what it did before.
        let epoch = SessionEpoch::new();
        epoch.look(start);
        epoch.look(start + secs(900));
        assert_eq!(epoch.cut(0), None);
    }

    #[test]
    fn ffmpeg_keeps_every_gap_that_is_not_cut() {
        let kept = secs(u64::from(crate::recording::BRIDGE_KEPT_GAP_SECONDS));
        assert!(SLEEP_CUT_AFTER < kept);
    }
}
