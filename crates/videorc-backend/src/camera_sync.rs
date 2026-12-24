//! Plan 279 M8: one clock for every camera.
//!
//! A camera's picture reaches Videorc some time after what it shows, and each
//! camera takes a different time. The faster ones are held back to the slowest,
//! by at most [`MAX_HOLD`], and the microphone moves later by as much, so a cut
//! between them never moves the lips. Pure rules only: who measures a delay,
//! who holds a frame and who shifts the sound are other modules.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The longest a camera is held back or the microphone moved, and the slowest
/// a camera may be to be lined up at all.
pub const MAX_HOLD: Duration = Duration::from_millis(250);
const MAX_HOLD_MS: i32 = MAX_HOLD.as_millis() as i32;
/// A camera's own trim, either way.
pub const MAX_TRIM_MS: i32 = 250;

/// What is known about one ready camera.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CameraTiming {
    /// How long after a sound the picture of the same moment arrives, as the
    /// Sync check measured it. `None` before a check. It can be a little under
    /// zero: the microphone has a delay of its own.
    pub measured_ms: Option<i32>,
    /// The streamer's own correction: more shows the camera later.
    pub trim_ms: i32,
}

impl CameraTiming {
    fn trim_ms(self) -> i32 {
        self.trim_ms.clamp(-MAX_TRIM_MS, MAX_TRIM_MS)
    }

    /// More than [`MAX_HOLD`] behind the sound: it is shown as it comes, and
    /// the others are not held back for it.
    pub fn is_too_slow(self) -> bool {
        self.measured_ms.is_some_and(|ms| ms > MAX_HOLD_MS)
    }

    /// Shown later means as if it had arrived earlier.
    fn arrival_ms(self, unmeasured_ms: i32) -> Option<i32> {
        (!self.is_too_slow()).then(|| self.measured_ms.unwrap_or(unmeasured_ms) - self.trim_ms())
    }
}

/// The delay every ready camera, and the microphone, is brought to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommonClock {
    /// How much later than it was made a moment is shown and heard.
    pub delay_ms: i32,
    /// A camera nobody checked is taken to be as late as the slowest checked
    /// one, so it isn't held back on a guess; its trim still counts.
    unmeasured_ms: i32,
}

impl CommonClock {
    /// Fewer than two ready cameras, or none checked or trimmed: `None`, and
    /// everything stays as it comes, the streamer's own Microphone sync too.
    pub fn of(cameras: &[CameraTiming]) -> Option<Self> {
        let known = |camera: &CameraTiming| camera.measured_ms.is_some() || camera.trim_ms() != 0;
        if cameras.len() < 2 || !cameras.iter().any(known) {
            return None;
        }
        let unmeasured_ms = cameras
            .iter()
            .filter(|camera| !camera.is_too_slow())
            .filter_map(|camera| camera.measured_ms)
            .max()
            .unwrap_or(0);
        let slowest = cameras
            .iter()
            .filter_map(|camera| camera.arrival_ms(unmeasured_ms))
            .max()?;
        Some(Self {
            delay_ms: slowest.min(MAX_HOLD_MS),
            unmeasured_ms,
        })
    }

    /// How much later than it arrives a camera's frame is shown.
    pub fn hold(self, camera: CameraTiming) -> Duration {
        camera
            .arrival_ms(self.unmeasured_ms)
            .map_or(Duration::ZERO, |arrival| {
                let hold = (self.delay_ms - arrival).clamp(0, MAX_HOLD_MS);
                Duration::from_millis(hold.unsigned_abs().into())
            })
    }

    /// It arrives later than this clock runs, so nothing can line it up: past
    /// the cap, or it joined a session whose clock was already fixed.
    pub fn is_too_late(self, camera: CameraTiming) -> bool {
        camera
            .arrival_ms(self.unmeasured_ms)
            .is_none_or(|arrival| arrival > self.delay_ms)
    }
}

/// The frames of a camera that is shown later than they arrive. A frame is on
/// show from its arrival plus the hold on, until the next one is: never sooner,
/// and never an earlier one again, whatever becomes of the hold.
#[derive(Debug)]
pub struct HeldFrames<T> {
    hold: Duration,
    waiting: VecDeque<(Instant, T)>,
    on_show: Option<T>,
    /// When the frame on show was due; `None` for one that never waited.
    due_at: Option<Instant>,
}

impl<T: Clone> HeldFrames<T> {
    /// `on_show`: what readers have been given until now.
    pub fn new(hold: Duration, on_show: Option<T>) -> Self {
        Self {
            hold,
            waiting: VecDeque::new(),
            on_show,
            due_at: None,
        }
    }

    pub fn hold(&self) -> Duration {
        self.hold
    }

    pub fn set_hold(&mut self, hold: Duration) {
        self.hold = hold;
    }

    /// `arrived`: when the camera delivered the frame. A background effect hands
    /// it over a little later, and that time counts towards the hold.
    pub fn push(&mut self, arrived: Instant, frame: T, now: Instant) {
        self.waiting.push_back((arrived, frame));
        // Nobody may be reading: keep only what a later tick can ask for.
        self.advance(now);
    }

    /// The frame to show at `now`; `None` until the first one is due.
    pub fn due(&mut self, now: Instant) -> Option<&T> {
        self.advance(now);
        self.on_show.as_ref()
    }

    pub fn due_at(&self) -> Option<Instant> {
        self.due_at
    }

    /// Forgets every frame and shows `frame` from now on: what waited must
    /// never be seen (the plain picture, when a background effect turns on).
    pub fn replace(&mut self, frame: Option<T>) {
        self.waiting.clear();
        self.on_show = frame;
        self.due_at = None;
    }

    fn advance(&mut self, now: Instant) {
        let is_due = |(arrived, _): &mut (Instant, T)| *arrived + self.hold <= now;
        while let Some((arrived, frame)) = self.waiting.pop_front_if(is_due) {
            self.on_show = Some(frame);
            self.due_at = Some(arrived + self.hold);
        }
    }

    /// Every frame it keeps, the one on show first.
    pub fn frames(&self) -> impl Iterator<Item = &T> {
        let waiting = self.waiting.iter().map(|(_, frame)| frame);
        self.on_show.iter().chain(waiting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(33);

    fn camera(measured_ms: impl Into<Option<i32>>, trim_ms: i32) -> CameraTiming {
        CameraTiming {
            measured_ms: measured_ms.into(),
            trim_ms,
        }
    }

    /// Each camera's hold, and the microphone's delay.
    fn align(cameras: &[CameraTiming]) -> (Vec<u128>, Option<i32>) {
        let clock = CommonClock::of(cameras);
        let hold = |camera: &CameraTiming| clock.map_or(0, |clock| clock.hold(*camera).as_millis());
        (
            cameras.iter().map(hold).collect(),
            clock.map(|clock| clock.delay_ms),
        )
    }

    #[test]
    fn faster_cameras_wait_for_the_slowest_and_so_does_the_microphone() {
        let cameras = [camera(40, 0), camera(120, 0), camera(-5, 0)];
        assert_eq!(align(&cameras), (vec![80, 0, 125], Some(120)));
    }

    #[test]
    fn one_camera_or_none_checked_changes_nothing() {
        for cameras in [
            vec![],
            vec![camera(120, 20)],
            vec![camera(None, 0), camera(None, 0)],
        ] {
            assert_eq!(CommonClock::of(&cameras), None, "{cameras:?}");
        }
    }

    #[test]
    fn a_camera_over_the_cap_is_left_alone_and_holds_nobody_back() {
        let cameras = [camera(40, 0), camera(251, 0), camera(120, 0)];
        assert_eq!(align(&cameras), (vec![80, 0, 0], Some(120)));
        assert_eq!(cameras.map(CameraTiming::is_too_slow), [false, true, false]);
        let at_the_cap = [camera(0, 0), camera(250, 0)];
        assert_eq!(align(&at_the_cap), (vec![250, 0], Some(250)));
        assert_eq!(CommonClock::of(&[camera(300, 0), camera(400, 0)]), None);
    }

    #[test]
    fn a_trim_moves_its_camera_against_the_others_and_the_sound() {
        // Later: only this camera waits longer.
        let later = [camera(40, 20), camera(120, 0)];
        assert_eq!(align(&later), (vec![100, 0], Some(120)));
        // Earlier, on the slowest: the rest and the voice move later instead.
        let earlier = [camera(40, 0), camera(120, -20)];
        assert_eq!(align(&earlier), (vec![100, 0], Some(140)));
        // By hand, with no check at all.
        let by_hand = [camera(None, 80), camera(None, 0)];
        assert_eq!(align(&by_hand), (vec![80, 0], Some(0)));
        // A trim never takes a camera or the microphone past the cap.
        let far = [camera(10, 250), camera(240, -250)];
        assert_eq!(align(&far), (vec![250, 0], Some(250)));
    }

    #[test]
    fn a_camera_nobody_checked_is_not_held_back() {
        let one = [camera(40, 0), camera(None, 0), camera(120, 0)];
        assert_eq!(align(&one), (vec![80, 0, 0], Some(120)));
        let trimmed = [camera(120, 0), camera(None, 30)];
        assert_eq!(align(&trimmed), (vec![0, 30], Some(120)));
    }

    #[test]
    fn a_clock_already_running_takes_in_a_camera_and_moves_nothing() {
        let clock = CommonClock::of(&[camera(40, 0), camera(120, 0)]).unwrap();
        assert_eq!(clock.hold(camera(80, 0)).as_millis(), 40);
        // Slower than all of them: as it comes, never the others later.
        assert_eq!(clock.hold(camera(200, 0)), Duration::ZERO);
        assert_eq!(clock.hold(camera(900, 0)), Duration::ZERO);
        let late = [80, 120, 121, 900].map(|ms| clock.is_too_late(camera(ms, 0)));
        assert_eq!(late, [false, false, true, true]);
    }

    #[test]
    fn a_frame_is_shown_once_it_is_old_enough_and_never_sooner() {
        let start = Instant::now();
        for hold in [1, 33, 80, 250].map(Duration::from_millis) {
            let mut frames = HeldFrames::new(hold, None);
            let mut arrived = Vec::new();
            let mut most = 0;
            for step in 0..3_000_u32 {
                let tick = start + Duration::from_millis(step.into());
                if step % 33 == 0 {
                    frames.push(tick, tick, tick);
                    arrived.push(tick);
                }
                most = most.max(frames.frames().count());
                let expected = arrived.iter().rfind(|at| **at + hold <= tick);
                assert_eq!(frames.due(tick), expected, "{hold:?} at {step} ms");
                assert_eq!(frames.due_at(), expected.map(|at| *at + hold));
            }
            // The frame on show and those on their way to it.
            assert!(
                most as u128 <= hold.as_millis() / 33 + 2,
                "{hold:?}: {most}"
            );
        }
    }

    #[test]
    fn frames_nobody_reads_do_not_pile_up() {
        let start = Instant::now();
        let mut frames = HeldFrames::new(Duration::from_millis(100), None);
        for n in 0..1_000 {
            let at = start + FRAME * n;
            frames.push(at, n, at);
            assert!(frames.frames().count() <= 5);
        }
    }

    #[test]
    fn a_changed_hold_never_shows_an_earlier_frame_again() {
        let start = Instant::now();
        let mut frames = HeldFrames::new(Duration::from_millis(40), Some(0));
        for n in 1..10 {
            let at = start + FRAME * n;
            frames.push(at, n, at);
        }
        let tick = start + FRAME * 9;
        assert_eq!(frames.due(tick), Some(&7));
        frames.set_hold(Duration::from_millis(250));
        for step in 0..150 {
            assert_eq!(frames.due(tick + Duration::from_millis(step)), Some(&7));
        }
        frames.set_hold(Duration::ZERO);
        assert_eq!(frames.due(tick + Duration::from_millis(150)), Some(&9));
    }

    #[test]
    fn a_replaced_frame_is_shown_at_once_and_nothing_that_waited_is() {
        let start = Instant::now();
        let mut frames = HeldFrames::new(Duration::from_millis(200), None);
        for n in 0..5 {
            let at = start + FRAME * n;
            frames.push(at, "plain", at);
        }
        let armed = start + FRAME * 4;
        frames.replace(Some("cover"));
        // Drawn 20 ms after it arrived, which is part of the 200.
        let drawn = armed + FRAME + Duration::from_millis(20);
        frames.push(armed + FRAME, "processed", drawn);
        for step in 0..500 {
            let shown = frames.due(armed + Duration::from_millis(step)).copied();
            let expected = if step < 233 { "cover" } else { "processed" };
            assert_eq!(shown, Some(expected), "{step} ms");
        }
    }
}
