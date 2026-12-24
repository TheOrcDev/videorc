//! Plan 279 M8: a camera's frames, held back to the common clock
//! ([`videorc_protocol::camera_timing`] has its rules). A picture reaches a
//! reader only once it is as old as the slowest camera's.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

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
