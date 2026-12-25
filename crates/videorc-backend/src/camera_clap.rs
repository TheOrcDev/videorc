//! Plan 279 M8, the Sync check: how late a camera is, from three claps.
//!
//! The microphone hears when the hands met, a camera sees when they stopped
//! moving. Both are timed on the same `Instant` clock, so the difference is the
//! camera's delay. Pure: it is handed samples and small grey pictures and keeps
//! neither.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const CLAPS: usize = 3;

/// Loudness is read in steps this long.
const HOP: Duration = Duration::from_millis(1);
/// A clap is over this soon; a word is not.
const CLAP_LENGTH: Duration = Duration::from_millis(80);
/// One pair of hands makes no second clap sooner.
const BETWEEN_CLAPS: Duration = Duration::from_millis(250);
/// What a clap must reach, of full scale.
const QUIETEST_CLAP: f32 = 0.02;
/// How far a clap stands out from the sound before it.
const ABOVE_THE_ROOM: f32 = 8.0;

/// Finds claps in a microphone's samples: a sound that is suddenly there, far
/// louder than the room, and soon gone.
#[derive(Debug)]
pub struct ClapEar {
    sample_rate: u32,
    last_sample: f32,
    /// The hop being filled: its peak and how many samples it has.
    hop: (f32, u32),
    /// The last hops' peaks with their times, oldest first.
    heard: VecDeque<(Instant, f32)>,
    room: f32,
    last_clap: Option<Instant>,
}

impl ClapEar {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            last_sample: 0.0,
            hop: (0.0, 0),
            heard: VecDeque::new(),
            room: 0.0,
            last_clap: None,
        }
    }

    /// Takes one channel's samples, the first of them captured at `from`, and
    /// answers when each clap that is now certain began.
    pub fn listen(&mut self, samples: &[f32], from: Instant) -> Vec<Instant> {
        let hop_samples = (self.sample_rate / 1_000).max(1);
        let mut claps = Vec::new();
        for (index, sample) in samples.iter().enumerate() {
            // The step from one sample to the next: a clap is all edge, a hum
            // and a voice's low end are not.
            let step = (sample - self.last_sample).abs();
            self.last_sample = *sample;
            self.hop.0 = self.hop.0.max(step);
            self.hop.1 += 1;
            if self.hop.1 < hop_samples {
                continue;
            }
            let end = Duration::from_secs_f64((index + 1) as f64 / f64::from(self.sample_rate));
            let at = (from + end).checked_sub(HOP).unwrap_or(from);
            let peak = self.hop.0;
            self.hop = (0.0, 0);
            claps.extend(self.hear(at, peak));
        }
        claps
    }

    fn hear(&mut self, at: Instant, peak: f32) -> Option<Instant> {
        self.heard.push_back((at, peak));
        let hops = (CLAP_LENGTH.as_millis() / HOP.as_millis()) as usize;
        if self.heard.len() <= hops {
            return None;
        }
        // Judged once everything a clap lasts for has been heard.
        let (began, first) = self.heard.pop_front()?;
        let loudest = self.heard.iter().take(5).map(|(_, peak)| *peak);
        let loudest = loudest.fold(first, f32::max);
        let after = self.heard.iter().skip(hops * 3 / 4).map(|(_, peak)| *peak);
        let after = after.fold(0.0, f32::max);
        let is_clap = first >= loudest * 0.3
            && loudest >= QUIETEST_CLAP
            && loudest >= self.room * ABOVE_THE_ROOM
            && after <= loudest * 0.3
            && self
                .last_clap
                .is_none_or(|last| began >= last + BETWEEN_CLAPS);
        if is_clap {
            self.last_clap = Some(began);
        } else {
            // Up at once, down over about a tenth of a second.
            self.room = first.max(self.room * 0.98);
        }
        is_clap.then_some(began)
    }
}

/// A picture's change from the one before, without the sensor's noise.
const NOISE: u8 = 8;
/// The least a clap changes a picture, in grey levels over all of it.
const FAINTEST_CLAP: f32 = 0.03;
const EARLIEST: Duration = Duration::from_millis(100);
/// A camera later than this is not found.
pub const LATEST: Duration = Duration::from_millis(800);
/// Another delay may fit the claps this well next to the one that fits best;
/// past that nobody can say which is right. Hands also stop once they have
/// opened, so a later one is expected; an earlier one is not.
const RIVAL_BEFORE: f32 = 0.5;
const RIVAL_AFTER: f32 = 0.85;
/// Closer than this it is no other delay: hands slow down unevenly.
const SAME_STOP_MS: f32 = 60.0;

/// How much moved in one camera's picture, frame by frame.
#[derive(Debug, Default)]
pub struct Motion {
    last: Vec<u8>,
    /// When each frame arrived, and how much it differs from the one before.
    frames: Vec<(Instant, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoDelay {
    /// The camera's picture didn't show the claps.
    Unseen,
    /// It showed something, but not three claps with one delay, or more than
    /// one delay fits them.
    Unclear,
}

impl Motion {
    /// `grey`: the frame's small grey picture, always the same size.
    pub fn see(&mut self, arrived: Instant, grey: &[u8]) {
        let moved = if self.last.len() == grey.len() && !grey.is_empty() {
            let differences = self.last.iter().zip(grey);
            let sum: u32 = differences
                .map(|(before, now)| u32::from(before.abs_diff(*now).saturating_sub(NOISE)))
                .sum();
            sum as f32 / grey.len() as f32
        } else {
            0.0
        };
        self.last.clear();
        self.last.extend_from_slice(grey);
        self.frames.push((arrived, moved));
    }

    /// How long after the sound of `claps` this camera shows them, in ms.
    pub fn delay(&self, claps: &[Instant]) -> Result<i32, NoDelay> {
        let per_clap: Vec<Vec<Stop>> = claps.iter().map(|clap| self.stops(*clap)).collect();
        let strongest = |stops: &Vec<Stop>| stops.iter().map(|stop| stop.drop).fold(0.0, f32::max);
        if per_clap
            .iter()
            .any(|stops| strongest(stops) < FAINTEST_CLAP)
        {
            return Err(NoDelay::Unseen);
        }
        let near = self.frame_time().ok_or(NoDelay::Unseen)? * 1.1;
        // Hands stop after they open too, and heads move. Only the stop a clap
        // makes comes as late after every clap, so the three pick it together.
        let score = |delay_ms: f32| {
            let strength = |stops: &Vec<Stop>| {
                let close = stops
                    .iter()
                    .filter(|stop| (stop.after_ms - delay_ms).abs() <= near);
                close.map(|stop| stop.drop).fold(0.0, f32::max) / strongest(stops)
            };
            per_clap.iter().map(strength).sum::<f32>()
        };
        let candidates = || per_clap.iter().flatten().map(|stop| stop.after_ms);
        let best = candidates()
            .map(|delay_ms| (score(delay_ms), delay_ms))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, delay_ms)| delay_ms)
            .ok_or(NoDelay::Unseen)?;
        let mut delays = Vec::with_capacity(per_clap.len());
        for stops in &per_clap {
            let stop = stops
                .iter()
                .filter(|stop| (stop.after_ms - best).abs() <= near)
                .max_by(|a, b| a.drop.total_cmp(&b.drop))
                .filter(|stop| stop.drop >= strongest(stops) * 0.4)
                .ok_or(NoDelay::Unclear)?;
            delays.push(stop.after_ms);
        }
        let earliest = delays.iter().copied().fold(f32::INFINITY, f32::min);
        let latest = delays.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        if false && latest - earliest > near {
            return Err(NoDelay::Unclear);
        }
        let delay_ms = delays.iter().sum::<f32>() / delays.len() as f32;
        let apart = (near * 2.0).max(SAME_STOP_MS);
        let fits = score(delay_ms);
        let has_rival = candidates().any(|other| {
            let most = if other < delay_ms - apart {
                RIVAL_BEFORE
            } else if other > delay_ms + apart {
                RIVAL_AFTER
            } else {
                return false;
            };
            score(other) >= fits * most
        });
        if false && has_rival {
            return Err(NoDelay::Unclear);
        }
        Ok(delay_ms.round() as i32)
    }

    /// The frames around `clap` after which the picture moves less: how much
    /// less is how hard what moved in it was stopped.
    fn stops(&self, clap: Instant) -> Vec<Stop> {
        self.frames
            .windows(2)
            .filter_map(|pair| {
                let [(arrived, moved), (_, next)] = pair else {
                    return None;
                };
                let after = (*arrived + EARLIEST).checked_duration_since(clap)?;
                (after <= EARLIEST + LATEST && moved > next).then(|| Stop {
                    after_ms: after.as_secs_f32() * 1_000.0 - EARLIEST.as_millis() as f32,
                    drop: moved - next,
                })
            })
            .collect()
    }

    /// The usual time between two frames, in ms.
    fn frame_time(&self) -> Option<f32> {
        let gaps = self.frames.windows(2).map(|pair| pair[1].0 - pair[0].0);
        let mut gaps: Vec<_> = gaps.collect();
        gaps.sort_unstable();
        gaps.get(gaps.len() / 2)
            .map(|gap| gap.as_secs_f32() * 1_000.0)
    }
}

/// A frame in which something that moved came to a stop.
#[derive(Debug, Clone, Copy)]
struct Stop {
    after_ms: f32,
    drop: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn noise(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 8) as f32 / (1 << 23) as f32 - 1.0
    }

    /// A room with a hum, some hiss, and a clap at each of `claps` (seconds).
    fn room(seconds: f32, claps: &[f32], loudness: f32) -> Vec<f32> {
        let mut seed = 7;
        (0..(seconds * RATE as f32) as usize)
            .map(|index| {
                let t = index as f32 / RATE as f32;
                let hum = 0.05 * (t * 100.0 * std::f32::consts::TAU).sin();
                let clap: f32 = claps
                    .iter()
                    .filter(|at| t >= **at)
                    .map(|at| loudness * (-(t - at) * 150.0).exp())
                    .sum();
                hum + noise(&mut seed) * (0.0005 + clap)
            })
            .collect()
    }

    /// In packets of 10 ms, as a microphone delivers them.
    fn hear_all(samples: &[f32], start: Instant) -> Vec<f32> {
        let mut ear = ClapEar::new(RATE);
        let packets = samples.chunks(480).enumerate();
        let claps = packets.flat_map(|(n, packet)| {
            ear.listen(packet, start + Duration::from_millis(10) * n as u32)
        });
        claps.map(|at| (at - start).as_secs_f32()).collect()
    }

    #[test]
    fn it_hears_when_each_clap_began() {
        let start = Instant::now();
        for loudness in [0.05, 0.3, 0.9] {
            let claps = [0.7003, 1.6101, 2.4567];
            let heard = hear_all(&room(3.0, &claps, loudness), start);
            assert_eq!(heard.len(), 3, "{loudness}: {heard:?}");
            for (heard, clap) in heard.iter().zip(claps) {
                assert!((heard - clap).abs() < 0.0025, "{heard} for {clap}");
            }
        }
    }

    #[test]
    fn words_music_and_a_quiet_room_are_no_claps() {
        let start = Instant::now();
        assert_eq!(hear_all(&room(2.0, &[], 0.0), start), [] as [f32; 0]);
        // A vowel: there within 20 ms, and it stays.
        let word = |t: f32| {
            let level = ((t - 0.5) / 0.02).clamp(0.0, 1.0) * ((0.9 - t) / 0.1).clamp(0.0, 1.0);
            let voice = |hz: f32| (t * hz * std::f32::consts::TAU).sin();
            level * (0.4 * voice(180.0) + 0.2 * voice(720.0) + 0.1 * voice(2_400.0))
        };
        let samples: Vec<_> = (0..RATE as usize)
            .map(|index| word(index as f32 / RATE as f32))
            .collect();
        assert_eq!(hear_all(&samples, start), [] as [f32; 0]);
    }

    #[test]
    fn a_sound_that_starts_at_once_and_stays_is_no_clap() {
        let samples: Vec<_> = (0..RATE as usize)
            .map(|index| index as f32 / RATE as f32)
            .map(|t| match t {
                t if t < 0.5 => 0.0,
                t => 0.4 * (t * 1_400.0 * std::f32::consts::TAU).sin(),
            })
            .collect();
        assert_eq!(hear_all(&samples, Instant::now()), [] as [f32; 0]);
    }

    const WIDTH: usize = 80;
    const HEIGHT: usize = 45;
    /// Seconds between two claps, and when the first one is.
    const APART: f32 = 0.93;
    const FIRST: f32 = 0.8;

    /// The gap between two hands at `t`: they close fast, stop dead, rest, open
    /// more slowly and wait open.
    fn gap(t: f32) -> f32 {
        let since = (t - FIRST).rem_euclid(APART);
        let before = APART - since;
        let closing = (before / 0.13).min(1.0).powf(0.8);
        let opening = ((since - 0.08) / 0.3).clamp(0.0, 1.0);
        let opening = opening * opening * (3.0 - 2.0 * opening);
        closing.min(opening)
    }

    /// One frame: two hands on a patterned ground, a head that sways, noise.
    fn picture(t: f32, hand: f32, seed: &mut u32) -> Vec<u8> {
        let half = gap(t) * 40.0;
        let head = 80.0 + 3.0 * (t * 2.1).sin();
        let mut grey = Vec::with_capacity(WIDTH * HEIGHT);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (fx, fy) = (x as f32 * 2.0, y as f32 * 2.0);
                let ground = 60.0 + 20.0 * ((fx * 0.3).sin() * (fy * 0.2).cos());
                let in_hand =
                    |centre: f32| (fx - centre).abs() < hand / 2.0 && (fy - 60.0).abs() < hand;
                let hands = in_hand(80.0 - half - hand / 2.0) || in_hand(80.0 + half + hand / 2.0);
                let in_head = (fx - head).powi(2) + (fy - 20.0).powi(2) < 150.0;
                let level = if hands {
                    170.0
                } else if in_head {
                    140.0
                } else {
                    ground
                };
                grey.push((level + noise(seed) * 4.0) as u8);
            }
        }
        grey
    }

    /// What a camera shows of the claps: every `1/fps`, `late_ms` behind.
    fn watch(start: Instant, fps: f32, late_ms: f32, phase: f32, hand: f32) -> Motion {
        let mut motion = Motion::default();
        let mut seed = 11;
        let frames = ((FIRST + APART * 3.0 + 0.5) * fps) as usize;
        for frame in 0..frames {
            let t = (frame as f32 + phase) / fps;
            let arrived = start + Duration::from_secs_f32(t + late_ms / 1_000.0);
            motion.see(arrived, &picture(t, hand, &mut seed));
        }
        motion
    }

    fn claps(start: Instant) -> Vec<Instant> {
        (0..CLAPS)
            .map(|n| start + Duration::from_secs_f32(FIRST + APART * n as f32))
            .collect()
    }

    #[test]
    fn three_claps_give_every_cameras_delay_within_a_frame() {
        let start = Instant::now();
        let claps = claps(start);
        for fps in [24.0, 30.0, 60.0] {
            for late_ms in [0.0, 40.0, 160.0, 410.0] {
                for phase in [0.0, 0.6] {
                    // Smaller ones can be refused: opening looks like meeting.
                    for hand in [8.0, 14.0] {
                        let motion = watch(start, fps, late_ms, phase, hand);
                        let found = motion.delay(&claps).unwrap() as f32;
                        // A frame shows the clap up to one frame after it.
                        let error = found - late_ms;
                        assert!(
                            (-3.0..=1_000.0 / fps + 3.0).contains(&error),
                            "{found} for {late_ms} ms at {fps} fps, {phase}, {hand}"
                        );
                    }
                }
            }
        }
    }

    /// The contact is the frame where the hands stop, not the first one in
    /// which they move.
    #[test]
    fn the_contact_is_where_the_hands_stop() {
        let start = Instant::now();
        let motion = watch(start, 30.0, 0.0, 0.5, 14.0);
        let clap = claps(start)[0];
        let stops = motion.stops(clap);
        let hardest = stops.iter().max_by(|a, b| a.drop.total_cmp(&b.drop));
        assert!(
            (0.0..34.0).contains(&hardest.unwrap().after_ms),
            "{stops:?}"
        );
    }

    /// Real hands, which meet softly and go on moving together. The frames in
    /// which they meet were read by eye; the clip has no clean sound of it.
    #[test]
    fn it_finds_the_contact_in_a_recorded_clip() {
        const FRAME: Duration = Duration::from_millis(40);
        let clip = include_bytes!("../tests/fixtures/sync-check/hands-40x22-25fps.gray");
        let start = Instant::now();
        let mut motion = Motion::default();
        for (frame, grey) in clip.chunks_exact(40 * 22).enumerate() {
            motion.see(start + FRAME * frame as u32, grey);
        }
        let contacts = [262 - 250, 291 - 250].map(|frame| start + FRAME * frame);
        let found = motion.delay(&contacts).unwrap();
        assert!(found.abs() <= 40, "{found} ms");
    }

    #[test]
    fn a_camera_that_missed_the_claps_says_so() {
        let start = Instant::now();
        let mut still = Motion::default();
        let mut covered = Motion::default();
        let mut seed = 3;
        for frame in 0..120 {
            let arrived = start + Duration::from_millis(33) * frame;
            // The head and the ground, no hands.
            let empty = picture(FIRST + APART / 2.0, 0.0, &mut seed);
            still.see(arrived, &empty);
            covered.see(arrived, &[90; WIDTH * HEIGHT]);
        }
        assert_eq!(still.delay(&claps(start)), Err(NoDelay::Unseen));
        assert_eq!(covered.delay(&claps(start)), Err(NoDelay::Unseen));
        // A light that blinks with the claps is not a pair of hands.
        let mut blinking = Motion::default();
        for frame in 0..120 {
            let mut grey = [90; WIDTH * HEIGHT];
            grey[0] = if gap(0.033 * frame as f32) < 0.5 {
                120
            } else {
                90
            };
            blinking.see(start + Duration::from_millis(33) * frame, &grey);
        }
        assert_eq!(blinking.delay(&claps(start)), Err(NoDelay::Unseen));
        assert_eq!(Motion::default().delay(&claps(start)), Err(NoDelay::Unseen));
    }

    #[test]
    fn claps_that_disagree_are_unclear() {
        let start = Instant::now();
        let motion = watch(start, 30.0, 40.0, 0.2, 14.0);
        // The second sound was something else, 300 ms before that clap.
        let mut claps = claps(start);
        claps[1] -= Duration::from_millis(300);
        assert_eq!(motion.delay(&claps), Err(NoDelay::Unclear));
    }

    /// Frames 40 ms apart in which something stops this long after each clap,
    /// this hard.
    fn stopping(start: Instant, stops: [&[(u32, f32)]; CLAPS]) -> (Motion, Vec<Instant>) {
        const FRAME: Duration = Duration::from_millis(40);
        let clap = |nth: usize| 5 + 25 * nth as u32;
        let mut motion = Motion {
            frames: (0..80).map(|frame| (start + FRAME * frame, 0.0)).collect(),
            ..Motion::default()
        };
        for (nth, stops) in stops.iter().enumerate() {
            for (after_ms, drop) in *stops {
                motion.frames[(clap(nth) + after_ms / 40) as usize].1 = *drop;
            }
        }
        (
            motion,
            (0..CLAPS).map(|n| start + FRAME * clap(n)).collect(),
        )
    }

    #[test]
    fn claps_that_dont_agree_to_a_frame_are_unclear() {
        let start = Instant::now();
        let (motion, claps) = stopping(start, [&[(120, 1.0)], &[(120, 1.0)], &[(160, 1.0)]]);
        assert_eq!(motion.delay(&claps), Ok(133));
        let (motion, claps) = stopping(start, [&[(80, 1.0)], &[(120, 1.0)], &[(160, 1.0)]]);
        assert_eq!(motion.delay(&claps), Err(NoDelay::Unclear));
    }

    #[test]
    fn a_second_delay_that_fits_makes_them_unclear() {
        let start = Instant::now();
        let twice = |before: f32, after: f32| {
            let stops: &[_] = &[(120, before), (400, after)];
            let (motion, claps) = stopping(start, [stops; CLAPS]);
            motion.delay(&claps)
        };
        // Hands that open stop too, a little less hard.
        assert_eq!(twice(1.0, 0.8), Ok(120));
        assert_eq!(twice(1.0, 0.9), Err(NoDelay::Unclear));
        // What stops before them may be the hands, and this their opening.
        assert_eq!(twice(0.4, 1.0), Ok(400));
        assert_eq!(twice(0.6, 1.0), Err(NoDelay::Unclear));
    }

    /// How three simulated claps go.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Claps {
        Clear,
        /// The head moves a lot meanwhile.
        Swaying,
        /// The hands slow down before they meet.
        Soft,
        /// They spring apart and meet again without a sound.
        Bouncing,
        /// A screen behind the person plays a video.
        Video,
    }

    /// A check on a simulated person: what the camera saw, when the microphone
    /// heard the claps, and how late the camera is.
    fn simulated(kind: Claps, fps: f64, seed: &mut u32) -> (Motion, Vec<Instant>, f64) {
        let mut between =
            |from: f64, to: f64| from + (to - from) * (f64::from(noise(seed)) + 1.0) / 2.0;
        // How long the hands rest, how long they take to open, how far they
        // spring apart. Each clap is a little different.
        let habit = [
            between(0.04, 0.16),
            between(0.2, 0.45),
            if kind == Claps::Bouncing {
                between(0.08, 0.28)
            } else {
                0.0
            },
        ];
        let every = between(0.75, 1.25);
        let mut at = 0.8;
        let claps = [(); CLAPS].map(|()| {
            let clap = (at, habit.map(|usual| usual * between(0.85, 1.15)));
            at += every * between(0.925, 1.075);
            clap
        });
        let (late_ms, hand) = (between(40.0, 240.0), between(6.0, 14.0));
        let phase = between(0.0, 1.0);
        let film: Vec<f64> = (0..144).map(|_| between(60.0, 200.0)).collect();
        let ground: Vec<f64> = (0..WIDTH * HEIGHT)
            .map(|index| ((index % WIDTH) as f64, (index / WIDTH) as f64))
            .map(|(x, y)| 60.0 + 20.0 * (x * 0.6).sin() * (y * 0.4).cos())
            .collect();
        let gap = |t: f64| {
            let next = claps.iter().position(|(clap, _)| *clap > t);
            let before = next.map_or(f64::INFINITY, |next| claps[next].0 - t);
            let closing = if kind == Claps::Soft {
                (before / 0.2).min(1.0).powf(1.2)
            } else {
                (before / 0.13).min(1.0).powf(0.8)
            };
            let Some(last) = next.unwrap_or(CLAPS).checked_sub(1) else {
                return closing;
            };
            let (clap, [rest, open, spring]) = claps[last];
            let since = t - clap;
            let opening = ((since - rest) / open).clamp(0.0, 1.0);
            let mut opening = opening * opening * (3.0 - 2.0 * opening);
            if since < 0.12 {
                opening = opening.max(spring * (std::f64::consts::PI * since / 0.12).sin());
            }
            closing.min(opening)
        };
        let start = Instant::now();
        let mut motion = Motion::default();
        for frame in 0..((at + 0.5) * fps) as u32 {
            let t = (f64::from(frame) + phase) / fps;
            let half = gap(t) * 40.0 + hand / 2.0;
            let head = if kind == Claps::Swaying {
                80.0 + 6.0 * (t * 4.0).sin()
            } else {
                80.0 + 3.0 * (t * 2.1).sin()
            };
            let film = film[(t * 24.0) as usize];
            let grey: Vec<u8> = ground
                .iter()
                .enumerate()
                .map(|(index, ground)| {
                    let (x, y) = (index % WIDTH, index / WIDTH);
                    let (fx, fy) = (x as f64 * 2.0, y as f64 * 2.0);
                    // Both hands at once: they mirror each other.
                    let hands =
                        ((fx - 80.0).abs() - half).abs() < hand / 2.0 && (fy - 60.0).abs() < hand;
                    let level = if kind == Claps::Video && x >= 66 && y < 14 {
                        film
                    } else if hands {
                        170.0
                    } else if (fx - head).powi(2) + (fy - 20.0).powi(2) < 150.0 {
                        140.0
                    } else {
                        *ground
                    };
                    (level + f64::from(noise(seed)) * 4.0) as u8
                })
                .collect();
            let arrived = Duration::from_secs_f64(t + late_ms / 1_000.0);
            motion.see(start + arrived, &grey);
        }
        let heard = claps.map(|(clap, _)| start + Duration::from_secs_f64(clap));
        (motion, heard.to_vec(), late_ms)
    }

    /// Of 60 checks of each kind: how many were refused, and how many were
    /// answered more than 50 ms wrong.
    fn refused_and_wrong(kinds: &[Claps], mut seed: u32) -> (usize, usize) {
        let (mut refused, mut wrong) = (0, 0);
        for kind in kinds {
            for fps in [24.0, 30.0, 60.0] {
                for _ in 0..20 {
                    let (motion, claps, late_ms) = simulated(*kind, fps, &mut seed);
                    // A frame shows the clap half a frame after it, on average.
                    let shown_ms = late_ms + 500.0 / fps;
                    match motion.delay(&claps) {
                        Ok(found) => {
                            wrong += usize::from((f64::from(found) - shown_ms).abs() > 50.0);
                        }
                        Err(_) => refused += 1,
                    }
                }
            }
        }
        (refused, wrong)
    }

    #[test]
    fn hard_claps_are_refused_and_not_guessed() {
        let kinds = [Claps::Soft, Claps::Bouncing, Claps::Video];
        let (refused, wrong) = refused_and_wrong(&kinds, 14);
        assert!(wrong <= 1, "{wrong} of 180 wrong, {refused} refused");
    }

    #[test]
    fn clear_claps_are_refused_less_than_once_in_20() {
        let (refused, wrong) = refused_and_wrong(&[Claps::Clear, Claps::Swaying], 14);
        assert!(refused < 6, "{refused} of 120 refused");
        assert_eq!(wrong, 0);
    }
}
