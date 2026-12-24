//! Plan 279 M8: one clock for every camera, for the backend that keeps it and
//! the app that says what it does.
//!
//! A camera's picture reaches Videorc some time after what it shows, and each
//! camera takes a different time. The faster ones are held back to the slowest,
//! by at most [`MAX_HOLD`], and the microphone moves later by as much, so a cut
//! between them never moves the lips. Pure rules only: who measures a delay,
//! who holds a frame and who shifts the sound are the backend's.

use std::time::Duration;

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
        // A saved time can be anything; none is that much ahead of its sound.
        let measured_ms = self.measured_ms.unwrap_or(unmeasured_ms).max(-MAX_HOLD_MS);
        (!self.is_too_slow()).then(|| measured_ms - self.trim_ms())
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
    /// At least one of its cameras was checked, not only trimmed by hand.
    is_measured: bool,
}

impl CommonClock {
    /// Fewer than two ready cameras, or none checked or trimmed: `None`, and
    /// everything stays as it comes, the streamer's own Microphone sync too.
    pub fn of(cameras: &[CameraTiming]) -> Option<Self> {
        let known = |camera: &CameraTiming| camera.measured_ms.is_some() || camera.trim_ms() != 0;
        if cameras.len() < 2 || !cameras.iter().any(known) {
            return None;
        }
        let slowest_measured = cameras
            .iter()
            .filter(|camera| !camera.is_too_slow())
            .filter_map(|camera| camera.measured_ms)
            .max();
        let unmeasured_ms = slowest_measured.unwrap_or(0);
        let slowest = cameras
            .iter()
            .filter_map(|camera| camera.arrival_ms(unmeasured_ms))
            .max()?;
        Some(Self {
            delay_ms: slowest.clamp(-MAX_HOLD_MS, MAX_HOLD_MS),
            unmeasured_ms,
            is_measured: slowest_measured.is_some(),
        })
    }

    /// Whether the Sync check sets the microphone, in place of the streamer's
    /// own Microphone sync: that corrects by ear what the check has measured,
    /// and both would count it twice.
    pub fn sets_microphone(self) -> bool {
        self.is_measured
    }

    /// How much later the microphone goes out. Without a check the streamer's
    /// `own_ms` stands, and only what a trim moved the cameras by comes on top.
    pub fn microphone_ms(self, own_ms: i32) -> i32 {
        if self.is_measured {
            self.delay_ms
        } else {
            own_ms + self.delay_ms
        }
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

#[cfg(test)]
mod tests {
    use super::*;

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
        // Every camera later: the sound earlier, and nobody waits for it.
        let all_later = [camera(None, 20), camera(None, 40)];
        assert_eq!(align(&all_later), (vec![0, 20], Some(-20)));
        // A trim never takes a camera or the microphone past the cap, and
        // neither does a saved time that can't be true.
        let far = [camera(10, 250), camera(240, -250)];
        assert_eq!(align(&far), (vec![250, 0], Some(250)));
        let broken = [camera(i32::MIN, 250), camera(-5, 250)];
        assert_eq!(align(&broken), (vec![250, 5], Some(-250)));
    }

    #[test]
    fn the_streamers_own_microphone_sync_stands_until_a_check() {
        let microphone = |cameras: &[CameraTiming]| {
            let clock = CommonClock::of(cameras).unwrap();
            (clock.sets_microphone(), clock.microphone_ms(-30))
        };
        assert_eq!(microphone(&[camera(40, 0), camera(120, 0)]), (true, 120));
        assert_eq!(microphone(&[camera(0, 0), camera(None, 0)]), (true, 0));
        // Trimmed by hand only: later moves one camera, earlier all the rest.
        assert_eq!(
            microphone(&[camera(None, 20), camera(None, 0)]),
            (false, -30)
        );
        assert_eq!(
            microphone(&[camera(None, -20), camera(None, 0)]),
            (false, -10)
        );
        // The one that was checked can't be lined up.
        assert_eq!(microphone(&[camera(400, 0), camera(None, 0)]), (false, -30));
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
}
