//! The time limit between key frames, for an encoder that only counts frames.
//!
//! A Media Foundation encoder makes a key frame every N frames. While the
//! computer keeps up that is every two seconds. After a stall the frames that
//! never came are missing from its count, so the next key frame comes later by
//! the length of the stall, and a viewer who joins or seeks waits that much
//! longer for a picture. VideoToolbox and FFmpeg take a limit in seconds
//! themselves.

const LIMIT_100NS: i64 = 2 * 10_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyFrameLimit {
    /// The encoder's own count: it makes a key frame every this many frames.
    every_frames: u32,
    last_key_100ns: Option<i64>,
    last_key_asked_for: bool,
    frames_since: u32,
    /// With its own key frame this many frames away or fewer, the encoder is not
    /// asked: a few lost frames would give two key frames in a row.
    near_frames: u32,
    asked: u32,
    answered: u32,
}

impl KeyFrameLimit {
    pub(crate) const fn new(every_frames: u32) -> Self {
        Self {
            every_frames,
            last_key_100ns: None,
            last_key_asked_for: false,
            frames_since: 0,
            near_frames: every_frames / 8,
            asked: 0,
            answered: 0,
        }
    }

    /// Whether the frame at `pts` has to become a key frame. Never while frames
    /// come steadily, or only a few are lost: the encoder's own count does it.
    pub(crate) fn is_due(&self, pts_100ns: i64) -> bool {
        self.last_key_100ns.is_some_and(|last| {
            pts_100ns.saturating_sub(last) >= LIMIT_100NS
                && self.frames_since.saturating_add(1 + self.near_frames) < self.every_frames
        })
    }

    /// The encoder took the frame at `pts`. The first one is always a key frame.
    pub(crate) fn submitted(&mut self, pts_100ns: i64, forced: bool) {
        if forced || self.last_key_100ns.is_none() {
            self.last_key_100ns = Some(pts_100ns);
            self.last_key_asked_for = forced;
            self.frames_since = 0;
            self.asked += u32::from(forced);
        } else {
            self.frames_since = self.frames_since.saturating_add(1);
        }
    }

    /// The encoder put out a key frame, with `pending` later frames still in it.
    pub(crate) fn key_frame_out(&mut self, pts_100ns: i64, pending: usize) {
        if self.last_key_asked_for && self.last_key_100ns == Some(pts_100ns) {
            self.answered += 1;
        }
        if self.last_key_100ns.is_none_or(|last| pts_100ns > last) {
            let pending = u32::try_from(pending).unwrap_or(u32::MAX);
            let apart = self.frames_since.saturating_sub(pending);
            if self.last_key_asked_for && apart.saturating_add(self.near_frames) < self.every_frames
            {
                // This encoder's count went on through the key frame it was
                // asked for, so each request costs an extra one. Where frames
                // are lost all the time that would double them: from here on
                // only a long stall is worth it.
                self.near_frames = self.every_frames / 2;
            }
            self.last_key_100ns = Some(pts_100ns);
            self.last_key_asked_for = false;
            self.frames_since = pending;
        }
    }

    /// How many key frames the encoder was asked for.
    pub(crate) const fn asked(&self) -> u32 {
        self.asked
    }

    /// How many of them it made. An encoder that ignores requests makes none.
    pub(crate) const fn answered(&self) -> u32 {
        self.answered
    }

    /// Whether the encoder's own key frame came as if it had not been asked.
    pub(crate) const fn count_went_on(&self) -> bool {
        self.near_frames > self.every_frames / 8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// An encoder that counts frames and answers `delay` frames late.
    struct Encoder {
        limit: Option<KeyFrameLimit>,
        fps: u32,
        delay: usize,
        /// Whether its count starts again after a key frame it was asked for.
        restarts: bool,
        /// Whether it takes no notice of a request.
        ignores: bool,
        count: u32,
        pending: VecDeque<(i64, bool)>,
        keys: Vec<u64>,
        asked: usize,
    }

    impl Encoder {
        fn new(fps: u32, delay: usize, restarts: bool) -> Self {
            Self {
                limit: Some(KeyFrameLimit::new(fps * 2)),
                fps,
                delay,
                restarts,
                ignores: false,
                count: 0,
                pending: VecDeque::new(),
                keys: Vec::new(),
                asked: 0,
            }
        }

        fn encode(&mut self, frames: impl IntoIterator<Item = u64>) {
            for frame in frames {
                let pts = i64::try_from(frame * 10_000_000 / u64::from(self.fps)).unwrap();
                let forced = self.limit.as_ref().is_some_and(|limit| limit.is_due(pts));
                self.asked += usize::from(forced);
                let answers = forced && !self.ignores;
                if answers && self.restarts {
                    self.count = 0;
                }
                let key = answers || self.count.is_multiple_of(self.fps * 2);
                self.count += 1;
                if key {
                    self.keys.push(frame);
                }
                self.pending.push_back((pts, key));
                let Some(limit) = self.limit.as_mut() else {
                    continue;
                };
                limit.submitted(pts, forced);
                while self.pending.len() > self.delay {
                    let (pts, key) = self.pending.pop_front().unwrap();
                    if key {
                        limit.key_frame_out(pts, self.pending.len());
                    }
                }
            }
        }

        /// The longest time from a key frame to the next one or to `end`.
        fn longest_wait(&self, end: u64) -> f64 {
            let next = self.keys.iter().skip(1).copied().chain([end]);
            let waits = self.keys.iter().zip(next).map(|(from, to)| to - from);
            waits.max().unwrap() as f64 / f64::from(self.fps)
        }

        /// How many key frames come within a second of the one before.
        fn close_together(&self) -> usize {
            let pairs = self.keys.windows(2);
            pairs
                .filter(|pair| pair[1] - pair[0] < u64::from(self.fps))
                .count()
        }
    }

    /// Ten minutes of frames, of which `lost` in a thousand never come.
    fn frames_with_losses(fps: u32, lost: u64) -> Vec<u64> {
        let mut random = 1_u64;
        (0..u64::from(fps) * 600)
            .filter(|frame| {
                random = random
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                *frame == 0 || (random >> 33) % 1_000 >= lost
            })
            .collect()
    }

    #[test]
    fn a_steady_recording_keeps_exactly_the_key_frames_it_had() {
        for fps in [24, 25, 30, 50, 60] {
            for delay in [0, 1, 3, 8] {
                for restarts in [true, false] {
                    let mut encoder = Encoder::new(fps, delay, restarts);
                    encoder.encode(0..u64::from(fps) * 60);
                    assert_eq!(encoder.asked, 0, "{fps} fps, {delay} frames late");
                    assert_eq!(encoder.keys.len(), 30);
                }
            }
        }
    }

    /// Single lost frames are ordinary on a weak graphics chip. An encoder whose
    /// count goes on through a request must not make two key frames in a row.
    #[test]
    fn single_lost_frames_bring_no_extra_key_frame() {
        for (fps, lost) in [(24, 5), (24, 20), (30, 5), (30, 20), (60, 5), (60, 20)] {
            for delay in [0, 3, 8] {
                for restarts in [true, false] {
                    let mut encoder = Encoder::new(fps, delay, restarts);
                    encoder.encode(frames_with_losses(fps, lost));
                    let what = format!("{fps} fps, {lost} in 1000 lost, {delay} frames late");
                    assert_eq!((encoder.asked, encoder.close_together()), (0, 0), "{what}");
                    let longest = encoder.longest_wait(u64::from(fps) * 600);
                    assert!(longest <= 2.25, "{what}: {longest} s");
                }
            }
        }
    }

    /// A computer that loses a tenth to a third of its frames all the time.
    #[test]
    fn lasting_losses_do_not_double_the_key_frames() {
        for fps in [30, 60] {
            for lost in [100, 150, 200, 300] {
                let mut encoder = Encoder::new(fps, 3, false);
                encoder.encode(frames_with_losses(fps, lost));
                let extra = encoder.close_together();
                assert!(extra <= 1, "{fps} fps, {lost} in 1000: {extra}");
                let limit = encoder.limit.as_ref().unwrap();
                assert!(limit.asked() <= 2 && limit.count_went_on());

                let mut encoder = Encoder::new(fps, 3, true);
                encoder.encode(frames_with_losses(fps, lost));
                assert_eq!(encoder.close_together(), 0, "{fps} fps, {lost} in 1000");
                let longest = encoder.longest_wait(u64::from(fps) * 600);
                assert!(longest < 2.5, "{fps} fps, {lost} in 1000: {longest} s");
                assert!(!encoder.limit.as_ref().unwrap().count_went_on());
            }
        }
    }

    #[test]
    fn a_stall_never_moves_the_next_key_frame_past_two_seconds() {
        for restarts in [true, false] {
            for delay in [0, 1, 3] {
                for stall in [15, 30, 45] {
                    let frames = || (0..70).chain(70 + stall..600);
                    let mut before = Encoder::new(30, delay, restarts);
                    before.limit = None;
                    before.encode(frames());
                    assert!(before.longest_wait(600) >= 2.0 + stall as f64 / 30.0 - 0.001);

                    let mut encoder = Encoder::new(30, delay, restarts);
                    encoder.encode(frames());
                    assert_eq!(encoder.asked, 1);
                    let longest = encoder.longest_wait(600);
                    assert!(
                        longest <= 2.0,
                        "{longest} s after a stall of {stall} frames"
                    );
                }
            }
        }
    }

    /// What the log says about each kind of encoder after one stall.
    #[test]
    fn the_log_tells_the_kinds_of_encoder_apart() {
        for (restarts, ignores, said) in [
            (true, false, (1, 1, false)),
            (false, false, (1, 1, true)),
            (false, true, (1, 0, true)),
        ] {
            for delay in [0, 1, 3] {
                let mut encoder = Encoder::new(30, delay, restarts);
                encoder.ignores = ignores;
                encoder.encode((0..70).chain(100..600));
                let limit = encoder.limit.unwrap();
                let says = (limit.asked(), limit.answered(), limit.count_went_on());
                assert_eq!(says, said, "restarts {restarts}, ignores {ignores}");
            }
        }
    }

    #[test]
    fn the_first_frame_after_a_long_stall_is_a_key_frame() {
        let mut encoder = Encoder::new(30, 1, true);
        encoder.encode((0..70).chain(270..400));
        assert_eq!(encoder.keys, [0, 60, 270, 330, 390]);
        assert_eq!(encoder.asked, 1);
    }

    /// A stall right where the encoder's own key frame comes: it is not asked
    /// for a second one.
    #[test]
    fn a_key_frame_the_encoder_makes_itself_is_not_asked_for() {
        let mut encoder = Encoder::new(30, 3, true);
        encoder.encode((0..60).chain(75..140));
        assert_eq!((encoder.asked, encoder.keys), (0, vec![0, 75, 135]));
    }
}
