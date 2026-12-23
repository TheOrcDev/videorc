//! The windows Videorc promises to leave out of its own screen capture
//! (Notes always, the Stream Manager while Hide from stream is on, the ring
//! light), held at the capture source and failing closed.
//!
//! Not every macOS keeps a window out of ScreenCaptureKit for its
//! `sharingType` (what was measured is in the app's `app/hide.rs`), so the
//! display filter's exclusion list is the whole promise. That list is built
//! from the windows on screen when it is built, and it takes a while to
//! change. In between, a protected window can be on the captured display and
//! not yet in the filter: Notes just opened, or it was minimized or on another
//! Space when the recording started and came back.
//!
//! So a display frame is published only when every protected window is in the
//! filter that took it, or is not on the captured display. Any other frame is
//! dropped (the last picture stays up on every output, which all read the one
//! store) and the filter is built again. Everything here is pure: the capture
//! asks the window server and passes the answer in.
//!
//! [`ProtectedWindows`] is the process-wide list, one per backend.
//! [`CaptureFilterGate`] is one capture's memory of its filter.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long after the stream said it took a new filter a frame can still come
/// from the old one: three frames at 30 a second.
pub const FILTER_SETTLE: Duration = Duration::from_millis(100);
/// How long after a protected window was last seen on the display a frame is
/// still held: longer than a frame takes to be handed over, so one captured
/// just before the window went, and delivered after, never gets through.
pub const SIGHTING_TAIL: Duration = Duration::from_millis(100);
/// The filter is asked for again at most this often while frames are held.
pub const REFRESH_EVERY: Duration = Duration::from_millis(100);
/// Frames held this long are said out loud: the picture is frozen.
pub const HOLD_NOTICE_AFTER: Duration = Duration::from_secs(2);

/// What a hold that lasts says, and its end (the screen capture's own health
/// codes: "Screen capture stopped", "Screen capture is back").
pub const HELD_MESSAGE: &str = "Your screen is paused in the recording because Videorc can't leave Notes, or another private window, out of it. Close that window or move it to another screen.";
pub const RELEASED_MESSAGE: &str = "Your screen is back in the recording.";

/// A rectangle in global screen points: x, y, width, height.
pub type Rect = (f64, f64, f64, f64);

/// Whether two rectangles share any area.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// The windows to leave out, as the app last said.
#[derive(Debug, Default)]
pub struct ProtectedWindows {
    wanted: Mutex<Wanted>,
}

#[derive(Debug, Default)]
struct Wanted {
    ids: Vec<u32>,
    /// The app says every change itself ([`ProtectedWindows::declare`]).
    declared: bool,
}

impl ProtectedWindows {
    /// The app's own word, sent before a window is shown and after it closed.
    pub fn declare(&self, ids: Vec<u32>) {
        let mut wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted.ids = normalized(ids);
        wanted.declared = true;
    }

    /// The list a capture start carries. It counts only while the app has
    /// declared none (Electron never does): a start that was already on its
    /// way would otherwise bring an older list back over a newer one.
    pub fn carried(&self, ids: &[u32]) {
        let mut wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        if !wanted.declared {
            wanted.ids = normalized(ids.to_vec());
        }
    }

    pub fn ids(&self) -> Vec<u32> {
        self.wanted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ids
            .clone()
    }
}

fn normalized(mut ids: Vec<u32>) -> Vec<u32> {
    ids.retain(|id| *id > 0);
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// What the capture has to ask the window server before a frame: is any of
/// these windows on screen, on any of these displays?
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub windows: Vec<u32>,
    /// `CGDirectDisplayID`s: where a display is can change while it is captured.
    pub displays: Vec<u32>,
}

/// The window server's answer to a [`Question`].
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The windows that were asked about, and the displays.
    pub windows: Vec<u32>,
    pub displays: Vec<u32>,
    /// Whether any of them is on the captured display. Unknown is yes.
    pub on_display: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameVerdict {
    Publish,
    /// Drop the frame. `refresh`: ask for the filter to be built again.
    Hold {
        refresh: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldNotice {
    Held,
    Released,
}

/// One capture's memory of the filter its frames were taken with.
#[derive(Debug, Default)]
pub struct CaptureFilterGate {
    wanted: Arc<ProtectedWindows>,
    /// The displays the stream may be showing now: none for a window source
    /// (its filter is that one window), two while a change is in flight.
    displays: Vec<u32>,
    /// The protected windows every filter that may be running holds.
    filtered: Vec<u32>,
    /// A frame captured up to here may come from an older filter.
    unsafe_until: Option<Instant>,
    refresh_asked_at: Option<Instant>,
    held_since: Option<Instant>,
    notice_sent: bool,
}

// Only ScreenCaptureKit's capture asks it anything.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl CaptureFilterGate {
    pub fn new(wanted: Arc<ProtectedWindows>) -> Self {
        Self {
            wanted,
            ..Self::default()
        }
    }

    /// The windows a new filter has to leave out.
    pub fn wanted_ids(&self) -> Vec<u32> {
        self.wanted.ids()
    }

    /// The stream is about to start with this filter: `display` is `None` for
    /// a window source.
    pub fn starts(&mut self, display: Option<u32>, filtered: &[u32]) {
        self.displays = display.into_iter().collect();
        self.filtered = filtered.to_vec();
        self.unsafe_until = None;
    }

    /// A new filter is about to be handed to the running stream. Until the
    /// stream says it took it, a frame can come from either.
    pub fn change_begins(&mut self, next_display: Option<u32>, next_filtered: &[u32]) {
        let Some(next) = next_display else {
            return;
        };
        if self.displays.is_empty() {
            self.filtered = next_filtered.to_vec();
        } else {
            self.filtered.retain(|id| next_filtered.contains(id));
        }
        if !self.displays.contains(&next) {
            self.displays.push(next);
        }
    }

    /// The stream took the new filter at `at`. A change that fails calls
    /// nothing: which filter runs is then unknown, and the gate stays at what
    /// both hold until a later change completes.
    pub fn change_done(&mut self, display: Option<u32>, filtered: &[u32], at: Instant) {
        // A late frame from before can show a window the old filter lacked,
        // whatever the stream shows now (one window included).
        let lacked =
            self.question().is_some() || filtered.iter().any(|id| !self.filtered.contains(id));
        self.displays = display.into_iter().collect();
        self.filtered = filtered.to_vec();
        if lacked {
            self.distrust_until(at + FILTER_SETTLE);
        }
        // Nothing left to hold for: a screen that stands still sends no frame
        // to say so.
        if self.question().is_none() {
            self.held_since = None;
        }
    }

    /// What to ask the window server before the next frame, or `None` when
    /// the filter holds every protected window (the normal case: no call).
    pub fn question(&self) -> Option<Question> {
        if self.displays.is_empty() {
            return None;
        }
        let windows = self.unfiltered();
        (!windows.is_empty()).then(|| Question {
            windows,
            displays: self.displays.clone(),
        })
    }

    /// Whether a frame captured at `captured_at` may be published at `now`.
    /// The answer must be from after the frame was captured. A list or a
    /// filter that changed since the question fails closed.
    pub fn admit(
        &mut self,
        captured_at: Instant,
        now: Instant,
        answer: Option<&Answer>,
    ) -> FrameVerdict {
        // The answer has to be about every display the stream may show now,
        // not only the one it showed when the question was asked.
        let answer = answer.filter(|answer| {
            self.displays
                .iter()
                .all(|display| answer.displays.contains(display))
        });
        let exposed = self.question().is_some_and(|question| {
            question.windows.iter().any(|id| {
                answer.is_none_or(|answer| answer.on_display || !answer.windows.contains(id))
            })
        });
        if exposed {
            self.distrust_until(now + SIGHTING_TAIL);
            let refresh = self
                .refresh_asked_at
                .is_none_or(|asked| now.saturating_duration_since(asked) >= REFRESH_EVERY);
            if refresh {
                self.refresh_asked_at = Some(now);
            }
            self.held_since.get_or_insert(now);
            return FrameVerdict::Hold { refresh };
        }
        if self.unsafe_until.is_some_and(|until| captured_at <= until) {
            self.held_since.get_or_insert(now);
            return FrameVerdict::Hold { refresh: false };
        }
        self.publish()
    }

    /// What a hold that lasts has to say, once each way.
    pub fn take_notice(&mut self, now: Instant) -> Option<HoldNotice> {
        match self.held_since {
            Some(since)
                if !self.notice_sent
                    && now.saturating_duration_since(since) >= HOLD_NOTICE_AFTER =>
            {
                self.notice_sent = true;
                Some(HoldNotice::Held)
            }
            None if self.notice_sent => {
                self.notice_sent = false;
                Some(HoldNotice::Released)
            }
            _ => None,
        }
    }

    fn publish(&mut self) -> FrameVerdict {
        self.held_since = None;
        FrameVerdict::Publish
    }

    /// Trial only.
    pub fn trace(&self) -> String {
        format!(
            "wanted {:?} filtered {:?} displays {:?} untrusted for {:?} more",
            self.wanted.ids(),
            self.filtered,
            self.displays,
            self.unsafe_until
                .map(|until| until.saturating_duration_since(Instant::now())),
        )
    }

    fn unfiltered(&self) -> Vec<u32> {
        let mut ids = self.wanted.ids();
        ids.retain(|id| !self.filtered.contains(id));
        ids
    }

    fn distrust_until(&mut self, until: Instant) {
        self.unsafe_until = Some(self.unsafe_until.map_or(until, |old| old.max(until)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTES: u32 = 412;
    const DISPLAY: u32 = 1;
    const SECOND: u32 = 2;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn gate(wanted: &[u32]) -> CaptureFilterGate {
        let list = Arc::new(ProtectedWindows::default());
        list.declare(wanted.to_vec());
        CaptureFilterGate::new(list)
    }

    fn answer(question: &Question, on_display: bool) -> Answer {
        Answer {
            windows: question.windows.clone(),
            displays: question.displays.clone(),
            on_display,
        }
    }

    #[test]
    fn a_window_in_the_filter_costs_nothing_and_publishes() {
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[NOTES]);
        assert_eq!(gate.question(), None);
        let now = Instant::now();
        assert_eq!(gate.admit(now, now, None), FrameVerdict::Publish);
    }

    #[test]
    fn a_window_source_never_asks_or_holds() {
        let mut gate = gate(&[NOTES]);
        gate.starts(None, &[]);
        assert_eq!(gate.question(), None);
        let now = Instant::now();
        assert_eq!(gate.admit(now, now, None), FrameVerdict::Publish);
    }

    #[test]
    fn notes_on_another_screen_or_out_of_sight_never_holds() {
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[]);
        let question = gate.question().expect("not in the filter: ask");
        assert_eq!(question.windows, vec![NOTES]);
        assert_eq!(question.displays, vec![DISPLAY]);
        let now = Instant::now();
        let away = answer(&question, false);
        assert_eq!(gate.admit(now, now, Some(&away)), FrameVerdict::Publish);
        assert_eq!(gate.take_notice(now + ms(5_000)), None);
    }

    #[test]
    fn no_answer_or_an_answer_about_other_windows_holds() {
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[]);
        let now = Instant::now();
        assert_eq!(
            gate.admit(now, now, None),
            FrameVerdict::Hold { refresh: true }
        );
        let stale = Answer {
            windows: vec![7],
            displays: vec![DISPLAY],
            on_display: false,
        };
        assert_eq!(
            gate.admit(now, now, Some(&stale)),
            FrameVerdict::Hold { refresh: false }
        );
    }

    #[test]
    fn a_frame_from_before_the_new_filter_is_held_even_if_it_arrives_after() {
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[]);
        let captured = Instant::now();
        let done = captured + ms(20);
        gate.change_begins(Some(DISPLAY), &[NOTES]);
        gate.change_done(Some(DISPLAY), &[NOTES], done);
        assert_eq!(gate.question(), None, "the filter holds it now");
        assert_eq!(
            gate.admit(captured, done + ms(5), None),
            FrameVerdict::Hold { refresh: false }
        );
        assert_eq!(
            gate.admit(done + FILTER_SETTLE, done + ms(110), None),
            FrameVerdict::Hold { refresh: false }
        );
        // Two frames at 30 a second after the stream said it took the filter.
        assert_eq!(
            gate.admit(done + ms(67), done + ms(92), None),
            FrameVerdict::Hold { refresh: false }
        );
        let after = done + FILTER_SETTLE + ms(1);
        assert_eq!(gate.admit(after, after, None), FrameVerdict::Publish);
    }

    #[test]
    fn a_frame_taken_while_notes_showed_is_held_after_notes_closed() {
        let list = Arc::new(ProtectedWindows::default());
        list.declare(vec![NOTES]);
        let mut gate = CaptureFilterGate::new(Arc::clone(&list));
        gate.starts(Some(DISPLAY), &[]);
        let seen = Instant::now();
        let question = gate.question().unwrap();
        gate.admit(seen, seen, Some(&answer(&question, true)));
        list.declare(Vec::new());
        // Taken just after the last look, before Notes went; handed over late.
        assert_eq!(
            gate.admit(seen + ms(8), seen + ms(33), None),
            FrameVerdict::Hold { refresh: false }
        );
        let after = seen + SIGHTING_TAIL + ms(1);
        assert_eq!(gate.admit(after, after, None), FrameVerdict::Publish);
    }

    #[test]
    fn a_change_in_flight_trusts_only_what_both_filters_hold() {
        // A scene switch to the second screen built from an older window
        // list, which doesn't have Notes.
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[NOTES]);
        gate.change_begins(Some(SECOND), &[]);
        let question = gate.question().expect("the next filter lacks Notes");
        assert_eq!(question.displays, vec![DISPLAY, SECOND]);
        let now = Instant::now();
        assert!(matches!(
            gate.admit(now, now, Some(&answer(&question, true))),
            FrameVerdict::Hold { .. }
        ));
        // The change failed: nothing is called, and it stays closed.
        assert!(gate.question().is_some());
    }

    #[test]
    fn an_answer_about_the_old_screen_says_nothing_about_the_new_one() {
        // Neon's review: Notes is on the second screen. The question was asked
        // while the first was captured, and a switch began before the frame
        // was judged.
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[]);
        let question = gate.question().unwrap();
        let not_on_the_first = answer(&question, false);
        gate.change_begins(Some(SECOND), &[]);
        let now = Instant::now();
        assert!(matches!(
            gate.admit(now, now, Some(&not_on_the_first)),
            FrameVerdict::Hold { .. }
        ));
    }

    #[test]
    fn a_late_screen_frame_is_held_after_a_switch_to_one_window() {
        // Neon's review: the window fills the screen, so nothing else tells
        // the late frame apart.
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[]);
        let captured = Instant::now();
        gate.change_begins(None, &[]);
        gate.change_done(None, &[], captured + ms(10));
        assert_eq!(
            gate.admit(captured, captured + ms(25), None),
            FrameVerdict::Hold { refresh: false }
        );
        let after = captured + ms(10) + FILTER_SETTLE + ms(1);
        assert_eq!(gate.admit(after, after, None), FrameVerdict::Publish);
    }

    #[test]
    fn a_switch_between_filters_that_both_hold_notes_never_holds() {
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[NOTES]);
        let now = Instant::now();
        gate.change_begins(Some(SECOND), &[NOTES]);
        assert_eq!(gate.admit(now, now, None), FrameVerdict::Publish);
        gate.change_done(Some(SECOND), &[NOTES], now);
        assert_eq!(gate.admit(now, now, None), FrameVerdict::Publish);
    }

    #[test]
    fn a_switch_from_a_window_to_a_screen_takes_the_screens_filter() {
        let mut gate = gate(&[NOTES]);
        gate.starts(None, &[]);
        gate.change_begins(Some(DISPLAY), &[NOTES]);
        assert_eq!(gate.question(), None);
        gate.change_begins(None, &[]);
        assert_eq!(gate.question(), None, "a window filter adds nothing");
        gate.change_done(None, &[], Instant::now());
        let now = Instant::now();
        assert_eq!(gate.admit(now, now, None), FrameVerdict::Publish);
    }

    #[test]
    fn the_filter_is_asked_for_again_ten_times_a_second_at_most() {
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[]);
        let start = Instant::now();
        let asked = (0..60u64)
            .filter(|frame| {
                let at = start + ms(frame * 16);
                gate.admit(at, at, None) == FrameVerdict::Hold { refresh: true }
            })
            .count();
        assert!((8..=10).contains(&asked), "{asked} in 960 ms");
    }

    #[test]
    fn a_long_hold_is_said_once_and_so_is_its_end() {
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[]);
        let start = Instant::now();
        gate.admit(start, start, None);
        assert_eq!(gate.take_notice(start + ms(1_999)), None);
        assert_eq!(gate.take_notice(start + ms(2_000)), Some(HoldNotice::Held));
        assert_eq!(gate.take_notice(start + ms(3_000)), None);
        let done = start + ms(3_000);
        gate.change_done(Some(DISPLAY), &[NOTES], done);
        let after = done + FILTER_SETTLE + ms(1);
        assert_eq!(gate.admit(after, after, None), FrameVerdict::Publish);
        assert_eq!(gate.take_notice(after), Some(HoldNotice::Released));
        assert_eq!(gate.take_notice(after), None);
    }

    #[test]
    fn a_still_screen_whose_filter_took_notes_is_never_called_paused() {
        let mut gate = gate(&[NOTES]);
        gate.starts(Some(DISPLAY), &[]);
        let start = Instant::now();
        gate.admit(start, start, None);
        gate.change_begins(Some(DISPLAY), &[NOTES]);
        gate.change_done(Some(DISPLAY), &[NOTES], start + ms(100));
        // No other frame comes: nothing on the screen changes.
        assert_eq!(gate.take_notice(start + ms(10_000)), None);
    }

    #[test]
    fn an_older_list_on_its_way_never_replaces_the_declared_one() {
        let list = ProtectedWindows::default();
        list.carried(&[9, 0, 9]);
        assert_eq!(
            list.ids(),
            vec![9],
            "until the app declares, a start's list counts"
        );
        list.declare(vec![NOTES]);
        list.carried(&[]);
        assert_eq!(list.ids(), vec![NOTES]);
    }

    #[test]
    fn displays_side_by_side_do_not_overlap() {
        let left = (0.0, 0.0, 1920.0, 1080.0);
        let right = (1920.0, 0.0, 1920.0, 1080.0);
        let across = (1900.0, 10.0, 640.0, 420.0);
        assert!(!rects_overlap(left, right));
        assert!(rects_overlap(left, across));
        assert!(rects_overlap(right, across));
    }

    /// A ScreenCaptureKit stand-in: every frame holds Notes when Notes is on
    /// the captured screen and the filter that took the frame lacks it.
    /// Frames arrive late and a filter takes a while to build and to apply.
    struct Capture {
        gate: Option<CaptureFilterGate>,
        list: Arc<ProtectedWindows>,
        /// When Notes is on screen, in ms.
        shown: Vec<(u64, u64)>,
        filter_holds_notes: bool,
        /// ScreenCaptureKit never answers with Notes in its list.
        filter_never_takes: bool,
    }

    const DELIVERY_MS: u64 = 25;
    const LIST_MS: u64 = 60;
    const APPLY_MS: u64 = 40;
    /// The stream says it took a filter this long before frames show it.
    const LAG_MS: u64 = 66;

    impl Capture {
        fn notes_on_screen(&self, at: u64) -> bool {
            self.shown
                .iter()
                .any(|(from, to)| (*from..*to).contains(&at))
        }

        /// Runs `until` ms at 60 frames a second. Answers the times of the
        /// published frames that show Notes, and how many were published.
        fn run(&mut self, start: Instant, until: u64) -> (Vec<u64>, usize) {
            let at = |t: u64| start + ms(t);
            let mut leaks = Vec::new();
            let mut published = 0;
            // (listed at, applied at) of a filter being built.
            let mut building: Option<(u64, u64, Option<bool>)> = None;
            let mut in_flight: Vec<(u64, bool)> = Vec::new();
            for t in 0..until {
                if let Some((listed_at, applied_at, listed)) = building.as_mut() {
                    if t == *listed_at {
                        let holds = !self.filter_never_takes && self.notes_on_screen(t);
                        *listed = Some(holds);
                        if let Some(gate) = self.gate.as_mut() {
                            gate.change_begins(Some(DISPLAY), if holds { &[NOTES] } else { &[] });
                        }
                    }
                    if t == *applied_at {
                        let filtered: &[u32] = if *listed == Some(true) { &[NOTES] } else { &[] };
                        if let Some(gate) = self.gate.as_mut() {
                            gate.change_done(Some(DISPLAY), filtered, at(t));
                        }
                    }
                    if t == *applied_at + LAG_MS {
                        self.filter_holds_notes = *listed == Some(true);
                        building = None;
                    }
                }
                if t % 16 == 0 {
                    in_flight.push((t, self.notes_on_screen(t) && !self.filter_holds_notes));
                }
                while let Some((captured, shows_notes)) = in_flight
                    .first()
                    .copied()
                    .filter(|(captured, _)| captured + DELIVERY_MS <= t)
                {
                    in_flight.remove(0);
                    let on_screen = self.notes_on_screen(t);
                    let verdict = match self.gate.as_mut() {
                        None => FrameVerdict::Publish,
                        Some(gate) => {
                            let question = gate.question();
                            let answer = question.as_ref().map(|q| answer(q, on_screen));
                            gate.admit(at(captured), at(t), answer.as_ref())
                        }
                    };
                    match verdict {
                        FrameVerdict::Publish => {
                            published += 1;
                            if shows_notes {
                                leaks.push(captured);
                            }
                        }
                        FrameVerdict::Hold { refresh } => {
                            if refresh && building.is_none() {
                                building = Some((t + LIST_MS, t + LIST_MS + APPLY_MS, None));
                            }
                        }
                    }
                }
            }
            (leaks, published)
        }
    }

    fn capture(gated: bool, shown: Vec<(u64, u64)>, filter_holds_notes: bool) -> Capture {
        let list = Arc::new(ProtectedWindows::default());
        list.declare(vec![NOTES]);
        let gate = gated.then(|| {
            let mut gate = CaptureFilterGate::new(Arc::clone(&list));
            gate.starts(
                Some(DISPLAY),
                if filter_holds_notes { &[NOTES] } else { &[] },
            );
            gate
        });
        Capture {
            gate,
            list,
            shown,
            filter_holds_notes,
            filter_never_takes: false,
        }
    }

    /// The four ways Notes comes onto the captured screen while it records.
    fn comings() -> Vec<(&'static str, Vec<(u64, u64)>)> {
        vec![
            ("opened during a recording", vec![(500, 3_000)]),
            (
                "minimized at the start, restored later",
                vec![(1_200, 3_000)],
            ),
            (
                "in and out of sight, fast",
                vec![(400, 430), (460, 520), (900, 3_000)],
            ),
        ]
    }

    #[test]
    fn no_published_frame_ever_shows_notes() {
        for (name, shown) in comings() {
            let (leaks, published) = capture(true, shown, false).run(Instant::now(), 3_000);
            assert_eq!(leaks, Vec::<u64>::new(), "{name}");
            assert!(
                published > 100,
                "{name}: the picture comes back ({published})"
            );
        }
    }

    /// Notes can't be put in the filter at all and is closed at any moment
    /// between two frames: the last frame that shows it still never gets out.
    /// (A window on screen for less than one frame's delivery, 25 ms here,
    /// could: nobody opens and closes Notes that fast.)
    #[test]
    fn closing_notes_that_never_got_filtered_shows_nothing_either() {
        for closes_at in 1_000..1_040 {
            let mut capture = capture(true, vec![(500, closes_at)], false);
            capture.filter_never_takes = true;
            let (leaks, _) = capture.run(Instant::now(), 2_000);
            assert_eq!(leaks, Vec::<u64>::new(), "closed at {closes_at} ms");
        }
    }

    #[test]
    fn without_the_gate_the_same_capture_shows_notes() {
        // The negative control: the stand-in does leak, so the test above
        // proves something.
        for (name, shown) in comings() {
            let (leaks, _) = capture(false, shown, false).run(Instant::now(), 3_000);
            assert!(!leaks.is_empty(), "{name}");
        }
    }

    #[test]
    fn the_picture_is_back_within_a_third_of_a_second() {
        let mut capture = capture(true, vec![(500, 3_000)], false);
        let (_, published) = capture.run(Instant::now(), 3_000);
        let frames = 3_000 / 16;
        assert!(
            frames - published <= 333 / 16 + 2,
            "{} of {frames} frames held",
            frames - published
        );
        assert_eq!(capture.list.ids(), vec![NOTES]);
    }
}
