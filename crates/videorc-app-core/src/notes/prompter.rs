//! Notes playing its text (plan 281): the states, the pace and the clock,
//! pure. The kit's `prompter` owns the page and says how far a line is; the
//! window owns the timer and hands the time in, so every rule here is a test.

use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::desktop::window_frames::WindowPrefsFile;

pub const WPM_MIN: u32 = 60;
pub const WPM_MAX: u32 = 300;
pub const WPM_STEP: u32 = 5;
/// A comfortable read-aloud pace (plan 281, "Pace").
pub const WPM_DEFAULT: u32 = 150;

/// The numbers counted in, one a second.
pub const COUNT_IN: u32 = 3;
const COUNT_STEP: Duration = Duration::from_secs(1);
/// After the wheel or a drag, the text is the reader's for this long.
pub const HOLD: Duration = Duration::from_secs(1);
/// A longer gap between two ticks moves the text by nothing: the computer
/// stalled, and nobody read on meanwhile.
pub const STALL: Duration = Duration::from_millis(500);
/// A gap this long was sleep: it waits, paused.
pub const SLEPT: Duration = Duration::from_secs(5);
/// Out of sight for this long pauses it.
pub const HIDDEN_PAUSES: Duration = Duration::from_secs(1);
/// A new pace takes this long, so the text never jerks.
const PACE_EASE: Duration = Duration::from_millis(200);
/// Never more redraws than this.
pub const FASTEST: Duration = Duration::from_micros(16_667);
/// The longest sleep between two looks: well under [`STALL`], or slow text on
/// a wide page would count each of its own pauses as a stall.
const WAIT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    /// 3, 2, 1: the text stands still.
    Counting,
    Playing,
    Paused,
    /// The last line is on the reading line.
    Ended,
}

impl PlayState {
    /// The status bar's word.
    pub fn words(self) -> &'static str {
        match self {
            Self::Counting => "Get ready",
            Self::Playing => "Playing",
            Self::Paused => "Paused",
            Self::Ended => "End",
        }
    }

    /// Something moves, or is about to.
    pub fn is_running(self) -> bool {
        matches!(self, Self::Counting | Self::Playing)
    }
}

/// How the text moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Motion {
    #[default]
    Smooth,
    /// A whole line at a time, with nothing gliding.
    Lines,
}

impl Motion {
    pub fn id(self) -> &'static str {
        match self {
            Self::Smooth => "smooth",
            Self::Lines => "lines",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "smooth" => Some(Self::Smooth),
            "lines" => Some(Self::Lines),
            _ => None,
        }
    }
}

/// What the page is like now, from the kit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Page {
    pub line_height: f32,
    pub words_per_line: f32,
    /// From here to the next whole device pixel, in px.
    pub to_next_step: f32,
    /// One device pixel: a smaller move changes nothing on screen.
    pub step: f32,
}

/// What a tick asks of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    None,
    /// Down the text, in px.
    By(f32),
    /// One line on.
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tick {
    pub page: Move,
    /// When to look again; `None` stops the timer: nothing moves until the
    /// reader does something.
    pub again: Option<Duration>,
}

const STILL: Tick = Tick {
    page: Move::None,
    again: None,
};

#[derive(Clone, Debug)]
pub struct Player {
    state: PlayState,
    wpm: u32,
    motion: Motion,
    /// The pace the text moves at, easing towards `wpm`.
    easing: Option<(f32, Instant)>,
    last_tick: Option<Instant>,
    counting_since: Option<Instant>,
    held_until: Option<Instant>,
    hidden_since: Option<Instant>,
    /// Line by line: how much of this line is read, 0 to 1. A part and not a
    /// time, so a new pace moves no line early.
    line_read: f32,
}

impl Player {
    pub fn new(settings: Settings) -> Self {
        Self {
            state: PlayState::Paused,
            wpm: settings.wpm,
            motion: settings.motion,
            easing: None,
            last_tick: None,
            counting_since: None,
            held_until: None,
            hidden_since: None,
            line_read: 0.0,
        }
    }

    pub fn state(&self) -> PlayState {
        self.state
    }

    pub fn wpm(&self) -> u32 {
        self.wpm
    }

    pub fn motion(&self) -> Motion {
        self.motion
    }

    pub fn settings(&self) -> Settings {
        Settings {
            wpm: self.wpm,
            motion: self.motion,
        }
    }

    /// The number to show while counting in.
    pub fn count(&self, now: Instant) -> Option<u32> {
        let since = self
            .counting_since
            .filter(|_| self.state == PlayState::Counting)?;
        let passed = now.saturating_duration_since(since).as_secs() as u32;
        (passed < COUNT_IN).then(|| COUNT_IN - passed)
    }

    /// Play from the editor: always counted in.
    pub fn start(&mut self, now: Instant) {
        self.state = PlayState::Counting;
        self.counting_since = Some(now);
        self.forget_time();
    }

    /// Space, and the Play or Pause button. Answers whether the page goes back
    /// to the top first (playing again after the end).
    pub fn toggle(&mut self, now: Instant) -> bool {
        match self.state {
            PlayState::Counting | PlayState::Playing => {
                self.pause();
                false
            }
            PlayState::Paused => {
                self.state = PlayState::Playing;
                self.forget_time();
                false
            }
            PlayState::Ended => {
                self.start(now);
                true
            }
        }
    }

    pub fn pause(&mut self) {
        self.state = PlayState::Paused;
        self.counting_since = None;
        self.forget_time();
    }

    /// The reader moved the page to somewhere: `at_end` when that is the last
    /// line.
    pub fn jumped(&mut self, at_end: bool) {
        self.line_read = 0.0;
        match (self.state, at_end) {
            (PlayState::Ended, false) => self.pause(),
            (PlayState::Playing | PlayState::Paused, true) => self.end(),
            _ => {}
        }
    }

    /// The wheel or a drag moves the page: it plays on a second after.
    pub fn held(&mut self, now: Instant) {
        self.held_until = Some(now + HOLD);
    }

    pub fn is_held(&self, now: Instant) -> bool {
        self.held_until.is_some_and(|until| now < until)
    }

    /// Faster or slower by `steps` of [`WPM_STEP`].
    pub fn change_pace(&mut self, steps: i32, now: Instant) {
        let wpm = self.wpm as i32 + steps * WPM_STEP as i32;
        self.set_pace(wpm.max(0) as u32, now);
    }

    /// To `wpm`, or the nearest pace allowed.
    pub fn set_pace(&mut self, wpm: u32, now: Instant) {
        let from = self.pace(now);
        self.wpm = wpm.clamp(WPM_MIN, WPM_MAX);
        self.easing = Some((from, now));
    }

    pub fn set_motion(&mut self, motion: Motion) {
        self.motion = motion;
        self.line_read = 0.0;
    }

    /// Words a minute right now.
    fn pace(&self, now: Instant) -> f32 {
        let to = self.wpm as f32;
        let Some((from, since)) = self.easing else {
            return to;
        };
        let part = now.saturating_duration_since(since).as_secs_f32() / PACE_EASE.as_secs_f32();
        from + (to - from) * part.clamp(0.0, 1.0)
    }

    /// Down the text, in px a second.
    fn speed(&self, page: &Page, now: Instant) -> f32 {
        page.line_height * (self.pace(now) / 60.0) / page.words_per_line.max(1.0)
    }

    /// How long the rest takes: the distance at this pace, breaths included.
    pub fn time_left(&self, remaining: f32, page: &Page) -> Duration {
        let speed = page.line_height * (self.wpm as f32 / 60.0) / page.words_per_line.max(1.0);
        Duration::from_secs_f32((remaining / speed.max(0.01)).clamp(0.0, 86_400.0))
    }

    /// The timer. `visible` is what the system says of the window.
    pub fn tick(&mut self, page: Option<&Page>, visible: bool, now: Instant) -> Tick {
        if !self.state.is_running() {
            return STILL;
        }
        let gap = self
            .last_tick
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        self.last_tick = Some(now);
        if gap >= SLEPT {
            self.pause();
            return STILL;
        }
        if visible {
            self.hidden_since = None;
        } else {
            let since = *self.hidden_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= HIDDEN_PAUSES {
                self.pause();
                return STILL;
            }
        }
        if let Some(since) = self.counting_since {
            let passed = now.saturating_duration_since(since);
            if passed < COUNT_STEP * COUNT_IN {
                let into = Duration::from_nanos((passed.as_nanos() % COUNT_STEP.as_nanos()) as u64);
                return Tick {
                    page: Move::None,
                    again: Some((COUNT_STEP - into).max(FASTEST)),
                };
            }
            self.counting_since = None;
            self.state = PlayState::Playing;
            return Tick {
                page: Move::None,
                again: Some(FASTEST),
            };
        }
        // The page has no size yet: the window is about to draw it.
        let Some(page) = page else {
            return Tick {
                page: Move::None,
                again: Some(FASTEST),
            };
        };
        if let Some(until) = self.held_until {
            if now < until {
                return Tick {
                    page: Move::None,
                    again: Some((until - now).clamp(FASTEST, WAIT)),
                };
            }
            self.held_until = None;
        }
        let gap = if gap > STALL { Duration::ZERO } else { gap };
        let speed = self.speed(page, now);
        if self
            .easing
            .is_some_and(|(_, since)| now.saturating_duration_since(since) >= PACE_EASE)
        {
            self.easing = None;
        }
        match self.motion {
            Motion::Smooth => {
                let by = speed * gap.as_secs_f32();
                // From where this move ends to the next pixel that changes.
                let pixel = page.step.max(0.01);
                let mut step = (page.to_next_step - by).rem_euclid(pixel);
                if step < pixel * 0.02 {
                    step += pixel;
                }
                Tick {
                    page: Move::By(by),
                    again: Some(
                        Duration::from_secs_f32(step / speed.max(0.01)).clamp(FASTEST, WAIT),
                    ),
                }
            }
            Motion::Lines => {
                let lines_a_second = (speed / page.line_height.max(1.0)).max(0.001);
                self.line_read += lines_a_second * gap.as_secs_f32();
                let page = if self.line_read < 1.0 {
                    Move::None
                } else {
                    // What a late timer ran over counts for the next line.
                    self.line_read = (self.line_read - 1.0).min(1.0);
                    Move::Line
                };
                let left = Duration::from_secs_f32((1.0 - self.line_read) / lines_a_second);
                Tick {
                    page,
                    // Often enough to notice sleep and a hidden window.
                    again: Some(left.clamp(FASTEST, WAIT)),
                }
            }
        }
    }

    /// The page reached its last line.
    pub fn end(&mut self) {
        self.state = PlayState::Ended;
        self.counting_since = None;
        self.forget_time();
    }

    fn forget_time(&mut self) {
        self.last_tick = None;
        self.held_until = None;
        self.hidden_since = None;
        self.easing = None;
        self.line_read = 0.0;
    }
}

/// The pace someone typed: the nearest one allowed, or `None` when it isn't a
/// number.
pub fn typed_pace(typed: &str) -> Option<u32> {
    let wpm: f64 = typed.trim().parse().ok()?;
    wpm.is_finite()
        .then(|| wpm.round().clamp(f64::from(WPM_MIN), f64::from(WPM_MAX)) as u32)
}

/// What is remembered between runs, beside the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub wpm: u32,
    pub motion: Motion,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wpm: WPM_DEFAULT,
            motion: Motion::Smooth,
        }
    }
}

/// `reduce_motion` is the system's setting: line by line then, until the
/// reader picks for themselves.
pub fn load_settings(prefs: &WindowPrefsFile, reduce_motion: bool) -> Settings {
    let map = prefs.load();
    let wpm = map
        .get("playWordsPerMinute")
        .and_then(Value::as_u64)
        .map_or(WPM_DEFAULT, |wpm| {
            (wpm.min(u64::from(WPM_MAX)) as u32).max(WPM_MIN)
        });
    let motion = map
        .get("playMotion")
        .and_then(Value::as_str)
        .and_then(Motion::parse)
        .unwrap_or(if reduce_motion {
            Motion::Lines
        } else {
            Motion::Smooth
        });
    Settings { wpm, motion }
}

/// Keeps every other key. An unreadable file is left alone: it may still hold
/// the text.
pub fn save_settings(prefs: &WindowPrefsFile, settings: Settings) -> Result<(), String> {
    prefs.try_load()?;
    let mut patch = Map::new();
    patch.insert("playWordsPerMinute".into(), Value::from(settings.wpm));
    patch.insert("playMotion".into(), Value::from(settings.motion.id()));
    prefs.save(patch).map_err(|error| error.to_string())
}

/// How many words a reader speaks. Chinese, Japanese and Thai have no spaces
/// between words: two of their letters count as one.
pub fn spoken_words(text: &str) -> f32 {
    text.split_whitespace()
        .map(|word| {
            let (mut unspaced, mut other) = (0u32, false);
            for letter in word.chars() {
                if has_no_spaces(letter) {
                    unspaced += 1;
                } else if letter.is_alphanumeric() {
                    other = true;
                }
            }
            unspaced as f32 / 2.0 + if other { 1.0 } else { 0.0 }
        })
        .sum()
}

fn has_no_spaces(letter: char) -> bool {
    matches!(
        letter as u32,
        0x0e00..=0x0eff // Thai, Lao
            | 0x1000..=0x109f // Myanmar
            | 0x1780..=0x17ff // Khmer
            | 0x3040..=0x30ff // Hiragana, Katakana
            | 0x3400..=0x4dbf
            | 0x4e00..=0x9fff
            | 0xf900..=0xfaff
            | 0x20000..=0x323af
    )
}

/// Where Play starts: the caret's line, or the next one with words when that
/// is blank. The first when the caret is at the very end (just typed) or only
/// blank lines follow it.
pub fn start_from(text: &str, caret: usize) -> usize {
    let mut caret = caret.min(text.len());
    while !text.is_char_boundary(caret) {
        caret -= 1;
    }
    if text[caret..].trim().is_empty() {
        caret = 0;
    }
    let line = text[..caret].rfind('\n').map_or(0, |end| end + 1);
    let rest = &text[caret..];
    let end = rest.find('\n').map_or(text.len(), |end| caret + end);
    if text[line..end].trim().is_empty() {
        caret + (rest.len() - rest.trim_start().len())
    } else {
        caret
    }
}

/// "4:05 left".
pub fn time_left_label(left: Duration) -> String {
    let seconds = left.as_secs_f32().round() as u64;
    format!("{}:{:02} left", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Page = Page {
        line_height: 46.0,
        words_per_line: 6.0,
        to_next_step: 1.0,
        step: 1.0,
    };

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn playing(now: Instant) -> Player {
        let mut player = Player::new(Settings::default());
        player.toggle(now);
        player
    }

    /// Runs the timer as the window does. Answers the px moved and the ticks.
    fn run(
        player: &mut Player,
        start: Instant,
        late: impl Fn(u32) -> Duration,
        for_: Duration,
    ) -> (f32, u32) {
        let (mut now, mut moved, mut ticks) = (start, 0.0f32, 0);
        let mut at = 0.0f32;
        while now < start + for_ {
            let page = Page {
                to_next_step: 1.0 - at.fract(),
                ..PAGE
            };
            let tick = player.tick(Some(&page), true, now);
            if let Move::By(by) = tick.page {
                moved += by;
                at += by;
            }
            let Some(again) = tick.again else { break };
            now += again + late(ticks);
            ticks += 1;
        }
        (moved, ticks)
    }

    #[test]
    fn it_counts_in_then_plays() {
        let now = Instant::now();
        let mut player = Player::new(Settings::default());
        player.start(now);
        assert_eq!(player.count(now), Some(3));
        assert_eq!(player.count(now + ms(1_001)), Some(2));
        assert_eq!(player.count(now + ms(2_500)), Some(1));
        for at in [0, 1_000, 2_000] {
            let tick = player.tick(Some(&PAGE), true, now + ms(at));
            assert_eq!(
                tick,
                Tick {
                    page: Move::None,
                    again: Some(ms(1_000))
                }
            );
        }
        player.tick(Some(&PAGE), true, now + ms(3_000));
        assert_eq!(player.state(), PlayState::Playing);
        assert_eq!(player.count(now + ms(3_000)), None);
    }

    #[test]
    fn pausing_the_count_in_moves_nothing() {
        let now = Instant::now();
        let mut player = Player::new(Settings::default());
        player.start(now);
        assert!(!player.toggle(now + ms(500)));
        assert_eq!(player.state(), PlayState::Paused);
        assert_eq!(player.tick(Some(&PAGE), true, now + ms(9_000)), STILL);
    }

    #[test]
    fn it_reads_at_the_pace_it_says_with_one_redraw_a_pixel() {
        let now = Instant::now();
        // 150 words a minute, 6 a line, 46 px a line: 19.17 px a second.
        let (moved, ticks) = run(&mut playing(now), now, |_| Duration::ZERO, ms(20_000));
        assert!((moved - 383.3).abs() < 3.0, "{moved}");
        assert!((380..=390).contains(&ticks), "{ticks}");
    }

    #[test]
    fn late_ticks_end_at_the_same_word() {
        let now = Instant::now();
        let (on_time, _) = run(&mut playing(now), now, |_| Duration::ZERO, ms(30_000));
        let (late, _) = run(
            &mut playing(now),
            now,
            |tick| ms(u64::from(tick % 7) * 5),
            ms(30_000),
        );
        assert!((on_time - late).abs() < 2.0, "{on_time} against {late}");
    }

    #[test]
    fn it_never_draws_more_than_sixty_times_a_second() {
        let now = Instant::now();
        let mut player = playing(now);
        let fast = Page {
            line_height: 140.0,
            words_per_line: 2.0,
            to_next_step: 0.1,
            step: 0.5,
        };
        player.tick(Some(&fast), true, now);
        let tick = player.tick(Some(&fast), true, now + ms(16));
        assert_eq!(tick.again, Some(FASTEST));
    }

    #[test]
    fn the_slowest_text_on_a_wide_page_still_moves() {
        let now = Instant::now();
        // 60 words a minute, 21 a line, 26 px a line: a pixel in 0.8 s.
        let page = Page {
            line_height: 26.0,
            words_per_line: 21.0,
            to_next_step: 1.0,
            step: 1.0,
        };
        let mut player = playing(now);
        player.change_pace(-100, now);
        let (mut at, mut moved) = (now, 0.0);
        while at < now + ms(20_000) {
            let tick = player.tick(Some(&page), true, at);
            if let Move::By(by) = tick.page {
                moved += by;
            }
            let again = tick.again.unwrap();
            assert!(again <= WAIT);
            // A timer that is late by as much as it slept.
            at += again + ms(200);
        }
        assert!((moved - 24.8).abs() < 1.5, "{moved}");
    }

    #[test]
    fn line_by_line_keeps_up_with_short_lines_and_late_timers() {
        let now = Instant::now();
        let mut player = playing(now);
        player.set_motion(Motion::Lines);
        // One word a line at 300 a minute: 0.2 s a line.
        player.change_pace(100, now);
        let page = Page {
            words_per_line: 1.0,
            ..PAGE
        };
        let (mut at, mut lines) = (now, 0);
        while at < now + ms(20_000) {
            let tick = player.tick(Some(&page), true, at);
            lines += u32::from(tick.page == Move::Line);
            at += tick.again.unwrap() + ms(8);
        }
        assert!((97..=101).contains(&lines), "{lines}");
    }

    #[test]
    fn a_stall_moves_nothing_and_sleep_pauses() {
        let now = Instant::now();
        let mut player = playing(now);
        player.tick(Some(&PAGE), true, now);
        let tick = player.tick(Some(&PAGE), true, now + ms(501));
        assert_eq!(tick.page, Move::By(0.0));
        assert_eq!(player.state(), PlayState::Playing);
        assert_eq!(player.tick(Some(&PAGE), true, now + ms(600_501)), STILL);
        assert_eq!(player.state(), PlayState::Paused);
    }

    #[test]
    fn a_second_out_of_sight_pauses_and_it_does_not_start_again() {
        let now = Instant::now();
        let mut player = playing(now);
        player.tick(Some(&PAGE), false, now);
        player.tick(Some(&PAGE), true, now + ms(400));
        player.tick(Some(&PAGE), false, now + ms(800));
        player.tick(Some(&PAGE), false, now + ms(1_200));
        assert_eq!(player.state(), PlayState::Playing, "0.4 s this time");
        player.tick(Some(&PAGE), false, now + ms(1_600));
        player.tick(Some(&PAGE), false, now + ms(1_800));
        assert_eq!(player.state(), PlayState::Paused);
        assert_eq!(player.tick(Some(&PAGE), true, now + ms(1_900)), STILL);
    }

    #[test]
    fn the_readers_own_scroll_is_left_alone_for_a_second() {
        let now = Instant::now();
        let mut player = playing(now);
        player.tick(Some(&PAGE), true, now);
        player.held(now);
        assert!(player.is_held(now + ms(900)));
        assert_eq!(
            player.tick(Some(&PAGE), true, now + ms(200)).page,
            Move::None
        );
        assert_eq!(
            player.tick(Some(&PAGE), true, now + ms(450)).page,
            Move::None
        );
        for at in [700, 950] {
            player.tick(Some(&PAGE), true, now + ms(at));
        }
        assert!(
            matches!(player.tick(Some(&PAGE), true, now + ms(1_010)).page, Move::By(by) if by > 0.0)
        );
    }

    #[test]
    fn a_new_pace_eases_in_and_stays_in_its_bounds() {
        let now = Instant::now();
        let mut player = playing(now);
        player.change_pace(10, now);
        assert_eq!(player.wpm(), 200);
        assert_eq!(player.pace(now), 150.0);
        assert!((player.pace(now + ms(100)) - 175.0).abs() < 1.0);
        assert_eq!(player.pace(now + ms(200)), 200.0);
        player.change_pace(-100, now);
        assert_eq!(player.wpm(), WPM_MIN);
        player.change_pace(100, now);
        assert_eq!(player.wpm(), WPM_MAX);
    }

    #[test]
    fn a_typed_pace_is_the_nearest_one_allowed_or_no_number() {
        for (typed, wpm) in [
            ("180", 180),
            (" 163 ", 163),
            ("162.5", 163),
            ("20", WPM_MIN),
            ("-5", WPM_MIN),
            ("0", WPM_MIN),
            ("301", WPM_MAX),
            ("99999999999999999999", WPM_MAX),
        ] {
            assert_eq!(typed_pace(typed), Some(wpm), "{typed:?}");
        }
        for typed in ["", "  ", "fast", "18o", "1 80", "inf", "NaN"] {
            assert_eq!(typed_pace(typed), None, "{typed:?}");
        }
    }

    #[test]
    fn a_far_pace_moves_no_line_early_and_none_twice() {
        // From the slowest to the fastest and back, late in a line.
        for (from, to) in [(WPM_MIN, WPM_MAX), (WPM_MAX, WPM_MIN)] {
            let now = Instant::now();
            let mut player = playing(now);
            player.set_motion(Motion::Lines);
            player.set_pace(from, now);
            player.easing = None;
            // Six words a line: 6 s at 60 a minute, 1.2 s at 300.
            let line = Duration::from_secs_f32(360.0 / from as f32);
            let mut at = now;
            while at + ms(20) < now + line.mul_f32(0.9) {
                at += ms(20);
                assert_eq!(player.tick(Some(&PAGE), true, at).page, Move::None);
            }
            player.set_pace(to, at);
            let changed = at;
            let mut moves = Vec::new();
            while moves.len() < 2 {
                at += ms(20);
                if player.tick(Some(&PAGE), true, at).page == Move::Line {
                    moves.push(at - changed);
                }
            }
            // A tenth of the line was left, and the next one takes its time.
            let next = 360.0 / to as f32;
            let gap = (moves[1] - moves[0]).as_secs_f32();
            assert!(moves[0] > ms(20), "{from} to {to}: {moves:?}");
            assert!((gap - next).abs() < 0.1 * next, "{from} to {to}: {moves:?}");
        }
    }

    #[test]
    fn the_end_waits_and_space_plays_again_from_the_top() {
        let now = Instant::now();
        let mut player = playing(now);
        player.end();
        assert_eq!(player.tick(Some(&PAGE), true, now), STILL);
        assert!(player.toggle(now), "back to the top");
        assert_eq!(player.state(), PlayState::Counting);
        player.end();
        player.jumped(false);
        assert_eq!(
            player.state(),
            PlayState::Paused,
            "a line back from the end"
        );
        player.jumped(true);
        assert_eq!(player.state(), PlayState::Ended);
    }

    #[test]
    fn line_by_line_moves_a_line_in_the_time_it_takes_to_read() {
        let now = Instant::now();
        let mut player = playing(now);
        player.set_motion(Motion::Lines);
        let (mut at, mut lines) = (now, 0);
        while at < now + ms(24_100) {
            let tick = player.tick(Some(&PAGE), true, at);
            lines += u32::from(tick.page == Move::Line);
            at += tick.again.unwrap();
        }
        // 6 words at 150 a minute: 2.4 s a line.
        assert_eq!(lines, 10);
    }

    #[test]
    fn time_left_is_the_distance_at_this_pace() {
        let player = Player::new(Settings::default());
        // Ten lines of six words at 150 a minute: 24 s.
        let left = player.time_left(460.0, &PAGE);
        assert!((left.as_secs_f32() - 24.0).abs() < 0.1);
        assert_eq!(time_left_label(left), "0:24 left");
        assert_eq!(time_left_label(ms(245_400)), "4:05 left");
        assert_eq!(player.time_left(0.0, &PAGE), Duration::ZERO);
    }

    #[test]
    fn play_starts_at_the_caret_or_at_the_top_after_typing() {
        let text = "One\nTwo\n\n";
        assert_eq!(start_from(text, 5), 5);
        assert_eq!(start_from(text, text.len()), 0);
        assert_eq!(start_from(text, 7), 0, "only blank lines after it");
        assert_eq!(start_from("žluť", 1), 0, "inside a letter");
        assert_eq!(start_from("", 9), 0);
        assert_eq!(start_from("\n\nHello", 0), 2, "blank lines at the start");
        assert_eq!(start_from("\n\nHello", 7), 2);
        assert_eq!(start_from("One\n\n\nTwo", 4), 6, "a blank line");
    }

    #[test]
    fn words_are_counted_as_they_are_spoken() {
        assert_eq!(spoken_words("one two  three\nfour"), 4.0);
        assert_eq!(spoken_words("well — yes"), 2.0, "a dash is not a word");
        assert_eq!(spoken_words("今日は良い天気"), 3.5);
        assert_eq!(spoken_words("GPUの話"), 2.0);
        assert_eq!(spoken_words("  "), 0.0);
    }

    #[test]
    fn settings_round_trip_beside_the_text_and_never_touch_an_unreadable_file() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = WindowPrefsFile::new(dir.path(), "notes-window.json", true);
        assert_eq!(load_settings(&prefs, false), Settings::default());
        super::super::save(&prefs, "Hello", super::super::FontScale::Lg).unwrap();
        let settings = Settings {
            wpm: 185,
            motion: Motion::Lines,
        };
        save_settings(&prefs, settings).unwrap();
        assert_eq!(load_settings(&prefs, false), settings);
        assert_eq!(super::super::load(&prefs).unwrap().0, "Hello");

        std::fs::write(
            prefs.path(),
            r#"{"playWordsPerMinute": 9000, "playMotion": "warp"}"#,
        )
        .unwrap();
        assert_eq!(
            load_settings(&prefs, false),
            Settings {
                wpm: WPM_MAX,
                motion: Motion::Smooth
            }
        );

        std::fs::write(prefs.path(), "{}").unwrap();
        assert_eq!(load_settings(&prefs, true).motion, Motion::Lines);
        save_settings(&prefs, Settings::default()).unwrap();
        assert_eq!(load_settings(&prefs, true).motion, Motion::Smooth, "picked");

        std::fs::write(prefs.path(), "{not json").unwrap();
        assert!(save_settings(&prefs, settings).is_err());
        assert_eq!(std::fs::read_to_string(prefs.path()).unwrap(), "{not json");
    }
}
