//! When the outline may show (plan 283). One rule above the others: it is
//! lit only while the running capture is known to leave it out, and goes dark
//! the moment that stops being known.
//!
//! - **Turned on:** on the screen until it is turned off, recording or not,
//!   once the exclusion has held for [`SETTLE`]. The platform's window stays
//!   up, clear, while a capture restarts: one that joins the capture filter
//!   mid-recording holds the picture for a moment (`protected_windows` in the
//!   backend); one that joined before Record never does.
//! - **A look** ([`LOOK_SHORT`], [`LOOK_LONG`]): the same, for its time. It
//!   ends itself and never what was turned on.
//! - **Off:** nothing exists: no window, no timer, no backend work.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::{BlindSpot, BlindSpotsStatus};

/// How long the capture must have left the window out before it lights:
/// longer than a frame from an older filter can take to arrive
/// (`FILTER_SETTLE` in the backend's `protected_windows`).
pub const SETTLE: Duration = Duration::from_millis(150);
/// How long the two looks show the outline.
pub const LOOK_SHORT: Duration = Duration::from_secs(3);
pub const LOOK_LONG: Duration = Duration::from_secs(10);
/// How long a look waits for the outline to be ready before it gives up.
pub const LOOK_WAIT: Duration = Duration::from_secs(2);

/// What the app knows of the running screen capture (`preview.screen.status`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureView {
    /// A capture runs and delivers.
    pub live: bool,
    pub source_id: Option<String>,
    /// It captures one window, which can hold no other window.
    pub one_window: bool,
    /// The windows its filter leaves out (macOS).
    pub left_out: Vec<u32>,
}

impl CaptureView {
    pub fn of(status: Option<&Value>) -> Self {
        let Some(status) = status else {
            return Self::default();
        };
        let text = |key: &str| status.get(key).and_then(Value::as_str);
        Self {
            live: text("state") == Some("live"),
            source_id: text("sourceId").map(str::to_string),
            one_window: text("sourceKind") == Some("window"),
            left_out: status
                .get("matchedProtectedWindowIds")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| u32::try_from(id.as_u64()?).ok())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// The platform's window, as the presenter reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowView {
    /// Its number in the capture's filter (macOS).
    pub number: Option<u32>,
    /// The system itself keeps it out of every capture (Windows).
    pub hidden_by_system: bool,
}

/// What should exist now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// Whether the backend should say where (`blindSpots.set`) and the
    /// platform's window be up, lit or clear.
    pub up: bool,
    /// Where to draw; kept while clear, so lighting up changes only that.
    pub spots: Vec<BlindSpot>,
    pub lit: bool,
}

/// Shown for a moment, whatever the switch says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    /// When it is over: once lit, after its time; before, when it gives up.
    until: Instant,
    /// Its time, until it is lit.
    waiting: Option<Duration>,
}

#[derive(Debug, Default)]
pub struct Model {
    on: bool,
    capture: CaptureView,
    /// The scene on stream shows a screen or a window. A capture can outlive
    /// that: it runs on after Screen is set to Off, or under Camera only.
    scene_shows_screen: bool,
    window: WindowView,
    status: BlindSpotsStatus,
    look: Option<Look>,
    /// Since when this very capture has been known to leave this very window
    /// out.
    left_out: Option<(Instant, Proof)>,
}

/// What an exclusion was seen for. Another source or another window is
/// another filter, however soon it follows: the wait starts over.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Proof {
    source_id: Option<String>,
    one_window: bool,
    window: WindowView,
}

impl Model {
    pub fn new(on: bool) -> Self {
        Self {
            on,
            ..Self::default()
        }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether the outline would show now but for the exclusion settling.
    pub fn wanted(&self) -> bool {
        self.on || self.look.is_some()
    }

    pub fn capture(&self) -> &CaptureView {
        &self.capture
    }

    pub fn status(&self) -> &BlindSpotsStatus {
        &self.status
    }

    pub fn set_on(&mut self, on: bool) {
        self.on = on;
        if !on {
            self.look = None;
        }
    }

    pub fn set_capture(&mut self, capture: CaptureView) {
        self.capture = capture;
    }

    pub fn set_scene_shows_screen(&mut self, shows: bool) {
        self.scene_shows_screen = shows;
    }

    /// Viewers see a screen, so a camera can cover part of it. Only what the
    /// control offers and says asks this; when the outline lights is
    /// [`Self::plan`]'s, from the capture and the backend's spots alone.
    pub fn has_screen(&self) -> bool {
        self.capture.live && self.scene_shows_screen
    }

    /// A look would show something the switch doesn't already.
    pub fn can_look(&self) -> bool {
        self.has_screen() && !self.on
    }

    pub fn set_window(&mut self, window: WindowView) {
        self.window = window;
    }

    pub fn set_status(&mut self, status: BlindSpotsStatus) {
        self.status = status;
    }

    /// Show it for `time`, recording or not. A newer look replaces an older.
    pub fn look(&mut self, time: Duration, now: Instant) {
        self.look = Some(Look {
            until: now + LOOK_WAIT,
            waiting: Some(time),
        });
    }

    /// The window is left out of the capture that runs now. No answer, an
    /// older list or another source's spots is no; so is a window the capture
    /// can't be told of, even beside a capture of one window: a talk show's
    /// own screen capture may run too.
    fn is_left_out(&self) -> bool {
        self.capture.live
            && self.capture.source_id.is_some()
            && (self.window.hidden_by_system
                || self.window.number.is_some_and(|number| {
                    self.capture.one_window || self.capture.left_out.contains(&number)
                }))
    }

    /// Bring everything in line with `now`; what should exist.
    pub fn plan(&mut self, now: Instant) -> Plan {
        self.look = self.look.filter(|look| now < look.until);
        let up = self.wanted();
        if !up {
            self.status = BlindSpotsStatus::default();
        }
        let spots = if up && self.capture.live && self.status.source_id == self.capture.source_id {
            self.status.spots.clone()
        } else {
            Vec::new()
        };
        let proof = Proof {
            source_id: self.capture.source_id.clone(),
            one_window: self.capture.one_window,
            window: self.window,
        };
        if !(up && self.is_left_out()) {
            self.left_out = None;
        } else if self.left_out.as_ref().is_none_or(|(_, of)| *of != proof) {
            self.left_out = Some((now, proof));
        }
        let settled = self
            .left_out
            .as_ref()
            .is_some_and(|(since, _)| now.saturating_duration_since(*since) >= SETTLE);
        // A session grabs the screen without a filter: nothing vouches for it.
        let lit = settled && !spots.is_empty() && self.status.hold.is_none();
        if lit
            && let Some(look) = self.look.as_mut()
            && let Some(time) = look.waiting.take()
        {
            look.until = now + time;
        }
        Plan { up, spots, lit }
    }

    /// When time alone changes the plan; `None` runs no timer.
    pub fn deadline(&self, now: Instant) -> Option<Instant> {
        let look = self.look.map(|look| look.until);
        let settles = self
            .left_out
            .as_ref()
            .map(|(since, _)| *since + SETTLE)
            .filter(|at| *at > now);
        look.into_iter().chain(settles).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blind_spots::{BlindSpotRect, BlindSpotShape};
    use serde_json::json;

    const SCREEN: &str = "screen:screencapturekit:1";
    const WINDOW: u32 = 977;

    fn capture(left_out: &[u32]) -> CaptureView {
        CaptureView::of(Some(&json!({
            "state": "live",
            "sourceKind": "screen",
            "sourceId": SCREEN,
            "matchedProtectedWindowIds": left_out,
        })))
    }

    fn status(source: &str) -> BlindSpotsStatus {
        let rect = BlindSpotRect {
            x: 10.0,
            y: 10.0,
            width: 200.0,
            height: 100.0,
        };
        BlindSpotsStatus {
            enabled: true,
            source_id: Some(source.into()),
            spots: vec![BlindSpot {
                frame: rect,
                covered: rect,
                shape: BlindSpotShape::Rectangle,
            }],
            hold: None,
        }
    }

    fn mac() -> WindowView {
        WindowView {
            number: Some(WINDOW),
            hidden_by_system: false,
        }
    }

    /// Turned on and excluded since `start`: it shows once that settled.
    fn turned_on(start: Instant) -> Model {
        let mut model = Model::new(true);
        model.set_capture(capture(&[WINDOW]));
        model.set_window(mac());
        model.set_status(status(SCREEN));
        model.plan(start);
        model
    }

    #[test]
    fn off_nothing_exists() {
        let now = Instant::now();
        let mut model = Model::new(false);
        model.set_capture(capture(&[WINDOW]));
        model.set_window(mac());
        model.set_status(status(SCREEN));
        assert_eq!(model.plan(now), Plan::default());
        assert_eq!(model.deadline(now), None, "no timer");
    }

    #[test]
    fn turned_on_it_stays_for_hours_with_no_timer() {
        let now = Instant::now();
        let mut model = turned_on(now);
        assert!(model.plan(now + SETTLE).lit);
        let hours = now + Duration::from_secs(5 * 60 * 60);
        assert!(model.plan(hours).lit);
        assert_eq!(model.deadline(hours), None);
        model.set_on(false);
        assert_eq!(model.plan(hours), Plan::default());
    }

    /// The owner's rule: a look never turns off what was turned on.
    #[test]
    fn a_look_ends_itself_and_nothing_else() {
        let now = Instant::now();
        for time in [LOOK_SHORT, LOOK_LONG] {
            let mut model = turned_on(now);
            let lit = now + SETTLE;
            assert!(model.plan(lit).lit);
            model.look(time, lit);
            assert!(model.plan(lit).lit, "no blink");
            assert!(model.plan(lit + time).lit, "still on when it ends");
            assert_eq!(model.deadline(lit + time), None);
            // Turned on during a look, it outlives it too.
            let mut late = turned_on(now);
            late.set_on(false);
            late.look(time, lit);
            late.plan(lit);
            late.set_on(true);
            assert!(late.plan(lit + SETTLE + time).lit);
            // Turned off during one, both go at once.
            model.look(time, lit);
            model.set_on(false);
            assert_eq!(model.plan(lit), Plan::default());
        }
    }

    #[test]
    fn a_look_is_offered_only_while_viewers_see_a_screen() {
        let mut model = Model::new(false);
        assert!(!model.can_look(), "nothing is known yet");
        model.set_capture(capture(&[]));
        assert!(!model.can_look(), "it runs on, but no scene shows it");
        model.set_scene_shows_screen(true);
        assert!(model.can_look());
        model.set_on(true);
        assert!(!model.can_look(), "it is on anyway");
        model.set_on(false);
        model.set_capture(CaptureView::of(None));
        assert!(!model.can_look(), "no capture");
    }

    #[test]
    fn a_newer_look_replaces_the_older() {
        let now = Instant::now();
        let mut model = turned_on(now);
        model.set_on(false);
        model.look(LOOK_LONG, now);
        model.plan(now);
        let lit = now + SETTLE;
        assert!(model.plan(lit).lit);
        let again = lit + Duration::from_secs(1);
        model.look(LOOK_SHORT, again);
        assert!(model.plan(again).lit, "no blink");
        assert_eq!(model.plan(again + LOOK_SHORT), Plan::default());
    }

    #[test]
    fn it_lights_only_after_the_exclusion_has_held() {
        let now = Instant::now();
        let mut model = turned_on(now);
        assert!(!model.plan(now).lit);
        assert_eq!(model.deadline(now), Some(now + SETTLE));
        assert!(!model.plan(now + SETTLE - Duration::from_millis(1)).lit);
        assert!(model.plan(now + SETTLE).lit);
        assert_eq!(model.deadline(now + SETTLE), None, "lit runs no timer");
    }

    #[test]
    fn every_way_of_not_knowing_keeps_it_dark() {
        let now = Instant::now();
        let later = now + Duration::from_secs(9);
        let dark = |name: &str, change: &dyn Fn(&mut Model)| {
            let mut model = turned_on(now);
            assert!(model.plan(now + SETTLE).lit);
            change(&mut model);
            assert!(!model.plan(now + SETTLE).lit, "{name}, at once");
            assert!(!model.plan(later).lit, "{name}, later");
        };
        dark("left the filter", &|m| m.set_capture(capture(&[])));
        dark("another window's number", &|m| {
            m.set_capture(capture(&[412]));
        });
        dark("no window number", &|m| m.set_window(WindowView::default()));
        dark("a new window, not in the filter yet", &|m| {
            m.set_window(WindowView {
                number: Some(WINDOW + 1),
                hidden_by_system: false,
            });
        });
        dark("no capture", &|m| m.set_capture(CaptureView::of(None)));
        dark("a capture without a word on windows", &|m| {
            m.set_capture(CaptureView::of(Some(&json!({
                "state": "live", "sourceKind": "screen", "sourceId": SCREEN,
            }))));
        });
        dark("a capture still starting", &|m| {
            m.set_capture(CaptureView {
                live: false,
                ..capture(&[WINDOW])
            });
        });
        dark("spots for another screen", &|m| {
            m.set_status(status("screen:screencapturekit:2"));
        });
        dark("nothing covered", &|m| {
            m.set_status(BlindSpotsStatus {
                spots: Vec::new(),
                ..status(SCREEN)
            });
        });
        dark("a session that can't leave it out", &|m| {
            m.set_status(BlindSpotsStatus {
                hold: Some(1),
                ..status(SCREEN)
            });
        });
        dark("switched off", &|m| m.set_on(false));
    }

    /// Taken away and made again, it would have to join the filter again.
    #[test]
    fn a_capture_that_restarts_keeps_the_window() {
        let now = Instant::now();
        let mut model = turned_on(now);
        assert!(model.plan(now + SETTLE).lit);
        model.set_capture(CaptureView::of(None));
        let between = model.plan(now + SETTLE);
        assert!(between.up && !between.lit && between.spots.is_empty());
    }

    #[test]
    fn a_lost_exclusion_settles_again_from_the_start() {
        let now = Instant::now();
        let mut model = turned_on(now);
        assert!(model.plan(now + SETTLE).lit);
        let lost = now + SETTLE + Duration::from_secs(1);
        model.set_capture(capture(&[]));
        assert!(!model.plan(lost).lit);
        model.set_capture(capture(&[WINDOW]));
        assert!(!model.plan(lost).lit, "back, not settled");
        assert!(model.plan(lost + SETTLE).lit);
    }

    /// Neon's review: none of these is ever "not left out" in between.
    #[test]
    fn another_source_or_window_settles_again_from_the_start() {
        let now = Instant::now();
        let other = "screen:screencapturekit:2";
        type Change<'a> = (&'a str, &'a dyn Fn(&mut Model));
        let changes: [Change<'_>; 3] = [
            ("another screen", &|m| {
                m.set_capture(CaptureView {
                    source_id: Some(other.into()),
                    ..capture(&[WINDOW])
                });
                m.set_status(status(other));
            }),
            ("one window, then its screen", &|m| {
                m.set_capture(CaptureView {
                    one_window: true,
                    ..capture(&[WINDOW])
                });
            }),
            ("a new window, already in the filter", &|m| {
                m.set_capture(capture(&[WINDOW, WINDOW + 1]));
                m.set_window(WindowView {
                    number: Some(WINDOW + 1),
                    hidden_by_system: false,
                });
            }),
        ];
        for (name, change) in changes {
            let mut model = turned_on(now);
            assert!(model.plan(now + SETTLE).lit);
            let at = now + Duration::from_secs(1);
            change(&mut model);
            assert!(!model.plan(at).lit, "{name}, at once");
            assert_eq!(model.deadline(at), Some(at + SETTLE), "{name}");
            assert!(model.plan(at + SETTLE).lit, "{name}, settled");
        }
    }

    #[test]
    fn a_window_nobody_can_name_is_never_lit() {
        let now = Instant::now();
        let mut model = turned_on(now);
        model.set_capture(CaptureView {
            one_window: true,
            ..capture(&[])
        });
        model.set_window(WindowView::default());
        model.plan(now);
        assert!(!model.plan(now + Duration::from_secs(9)).lit);
    }

    #[test]
    fn a_window_capture_and_windows_need_no_filter() {
        let now = Instant::now();
        let mut one_window = turned_on(now);
        one_window.set_capture(CaptureView {
            one_window: true,
            ..capture(&[])
        });
        one_window.plan(now);
        assert!(one_window.plan(now + SETTLE).lit);
        let mut windows = turned_on(now);
        windows.set_capture(capture(&[]));
        windows.set_window(WindowView {
            number: None,
            hidden_by_system: true,
        });
        windows.plan(now);
        assert!(windows.plan(now + SETTLE).lit);
    }

    #[test]
    fn a_look_shows_for_its_time_and_goes_by_itself() {
        for time in [LOOK_SHORT, LOOK_LONG] {
            looks_for(time);
        }
    }

    fn looks_for(time: Duration) {
        let now = Instant::now();
        let mut model = Model::new(false);
        model.set_capture(capture(&[]));
        model.look(time, now);
        let asked = model.plan(now);
        assert!(asked.up && !asked.lit);
        // The window came up, the backend answered, the filter took it.
        let ready = now + Duration::from_millis(400);
        model.set_window(mac());
        model.set_status(status(SCREEN));
        model.set_capture(capture(&[WINDOW]));
        model.plan(ready);
        let shown = ready + SETTLE;
        assert!(model.plan(shown).lit);
        assert!(model.plan(shown + time - Duration::from_millis(1)).lit);
        assert_eq!(model.deadline(shown), Some(shown + time));
        assert_eq!(model.plan(shown + time), Plan::default());
        assert_eq!(model.deadline(shown + time), None);
    }

    #[test]
    fn a_look_that_cannot_show_gives_up() {
        let now = Instant::now();
        let mut model = Model::new(false);
        model.set_capture(capture(&[]));
        model.set_window(mac());
        model.look(LOOK_LONG, now);
        model.set_status(status(SCREEN));
        assert!(!model.plan(now + Duration::from_secs(1)).lit);
        assert_eq!(model.plan(now + LOOK_WAIT), Plan::default());
    }
}
