//! Point (plan 274 S1): "look at this" draws a ring where the pointer was
//! when the word was said, on every output; the Point here key does the same
//! without a word.
//!
//! Everything here is pure except [`PointControl`], the one mutex that the
//! RPCs, Sidekick's listening (`captions.rs`) and the render loop share:
//!
//! - The grammar ([`parse`]) finds pointing phrases ("look at this", "right
//!   here"), look words ("circle this", "zoom in on that") and clears ("never
//!   mind", "clear that") in a transcript part, each with the byte offset of
//!   the word that points. It is a fixed list, never a model: it never
//!   guesses, and a bare "okay" never clears (creators say it mid-sentence).
//! - The pointer history ([`PointerHistory`]) keeps 10 s of where the pointer
//!   was, sampled at 30 Hz by the render loop while Point is on. A phrase is
//!   placed where the pointer was when its pointing word was spoken, not
//!   where it drifted to by the time the text arrived (0.3 to 1 s later on
//!   the fast stream, 1 to 6 s in the 3 s pieces that stand in for it).
//! - The mark ([`PointMark`]) eases in over 150 ms, holds (3 s by default)
//!   and fades over 300 ms; with Reduce Motion it appears and disappears.
//!   There is never more than one: a second mark replaces the first.
//!
//! The mark lives in the base capture source's own fractions (the same
//! space as Focus zoom's [`SourcePoint`]), so it rides a scene glide and a
//! zoom. The compositor draws it after the scene on the primary, stream and
//! program legs; the ISO legs never get it (plan 274 D6). Hide screen, a
//! takeover on air, a performance check or a scene with no screen removes
//! it in the same tick.
//!
//! Privacy: pointer samples stay in this process for 10 s and are dropped
//! when Point turns off; transcript text is matched and dropped, never
//! stored or logged here.

use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use crate::focus_zoom::{SourcePoint, base_source_index};
use crate::focus_zoom_pointer::PointerPlatform;
use crate::protocol::{
    PointHearing, PointListen, PointLook, PointSetParams, PointStatus, Scene, SourceSelection,
};
pub use crate::say_point_match::{FracRect, NameKind, NameQuery, Place};

/// The event every change of Point's status goes out as.
pub const CHANGED_EVENT: &str = "point.changed";

/// How long a mark eases in.
pub const EASE_IN: Duration = Duration::from_millis(150);
/// How long a mark fades out after its hold.
pub const FADE_OUT: Duration = Duration::from_millis(300);
/// The default hold (plan 274: 3 s; the app offers 2, 3 and 5).
pub const DEFAULT_HOLD: Duration = Duration::from_secs(3);
pub const MIN_HOLD: Duration = Duration::from_secs(1);
pub const MAX_HOLD: Duration = Duration::from_secs(10);

/// How far back the pointer history reaches. A phrase whose pointing word is
/// older than this is dropped: it is too late to mean anything. Long enough
/// for a word at the start of a 3 s piece whose answer took a while.
pub const HISTORY_SPAN: Duration = Duration::from_secs(10);
/// The history's sampling interval (30 Hz).
pub const SAMPLE_EVERY: Duration = Duration::from_millis(33);
/// A sample this close to the spoken moment answers it.
pub const MATCH_WINDOW: Duration = Duration::from_millis(100);
const HISTORY_CAPACITY: usize = 320;

pub const NO_SCREEN_REASON: &str = "Point needs a screen or window in the scene.";
pub const HIDDEN_REASON: &str = "Point is off while the screen is hidden.";
pub const TAKEOVER_REASON: &str = "Point is off while a takeover screen is on air.";
pub const BENCHMARK_REASON: &str = "Point is off during a performance check.";
pub const PLATFORM_REASON: &str =
    "Point here needs the pointer, and Videorc can't read it on this computer yet.";
/// Shown for a window shared through the Linux desktop portal, which says
/// nothing of where the window is, as Focus zoom's.
pub const SHARED_WINDOW_REASON: &str =
    "Point can't find the pointer over a shared window here. Share the screen to point.";

// ---------------------------------------------------------------------------
// Grammar
// ---------------------------------------------------------------------------

/// What a phrase asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointCommand {
    /// Mark where the pointer was; `Some` when a look word chose the look
    /// ("zoom in on this"), `None` for the default look.
    Point(Option<PointLook>),
    /// Plan 274 S4: mark the one place on screen these words name ("the
    /// Save button", "line 40", "highlight the error at the bottom").
    Name {
        query: NameQuery,
        look: Option<PointLook>,
    },
    /// Remove the mark now.
    Clear,
}

impl PointCommand {
    pub fn is_name(&self) -> bool {
        matches!(self, Self::Name { .. })
    }
}

/// One command found in a transcript part. `anchor` is the byte offset of
/// the word that points ("this", "here"), of the name's first word, or of
/// the clear phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointPhrase {
    pub command: PointCommand,
    pub anchor: usize,
}

struct Token {
    word: String,
    start: usize,
}

fn tokens(text: &str) -> Vec<Token> {
    let mut result = Vec::new();
    let mut start = None;
    for (index, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        if c.is_alphanumeric() || c == '\'' || c == '’' {
            start.get_or_insert(index);
        } else if let Some(start) = start.take() {
            result.push(Token {
                word: text[start..index].to_lowercase().replace('’', "'"),
                start,
            });
        }
    }
    result
}

fn is_target(word: &str) -> bool {
    matches!(word, "this" | "that" | "here")
}

/// "that" used as a conjunction, not as a pointer: "highlight that this
/// matters", "circle that we…".
fn conjunction_follows(next: Option<&str>) -> bool {
    matches!(
        next,
        Some(
            "this"
                | "the"
                | "it"
                | "we"
                | "you"
                | "i"
                | "they"
                | "he"
                | "she"
                | "there"
                | "a"
                | "an"
                | "is"
                | "was"
                | "if"
        )
    )
}

fn negated(words: &[Token], at: usize) -> bool {
    at > 0
        && matches!(
            words[at - 1].word.as_str(),
            "don't" | "dont" | "not" | "never" | "didn't" | "doesn't"
        )
}

/// Plan 274 S4: the longest a name may be, in words.
const MAX_NAME_WORDS: usize = 4;

/// Words that never belong to a name between "the" and its kind: "the next
/// line", "the first error", "the other button" name nothing on screen.
fn breaks_a_name(word: &str) -> bool {
    matches!(
        word,
        "the"
            | "a"
            | "an"
            | "this"
            | "that"
            | "these"
            | "those"
            | "my"
            | "your"
            | "our"
            | "their"
            | "its"
            | "his"
            | "her"
            | "next"
            | "last"
            | "first"
            | "previous"
            | "same"
            | "other"
            | "whole"
            | "entire"
            | "only"
            | "one"
            | "is"
            | "was"
            | "and"
            | "or"
            | "of"
            | "to"
            | "it"
            | "we"
            | "you"
            | "i"
    )
}

/// Words that end "where it says …".
fn ends_a_quote(word: &str) -> bool {
    matches!(
        word,
        "and" | "but" | "so" | "then" | "okay" | "ok" | "please" | "now" | "which" | "because"
    )
}

/// A place phrase at `at`: "(at|on|in|to) (the) top|bottom (left|right)",
/// "(on the) left|right", "(in the) middle". The place and the index after it.
/// A bare one-word place ("…, right?", "line 40, top") is talk, not a place:
/// it needs "the" before it or "corner", "side" or "edge" after it; a bare
/// corner ("top left") is still one (Neon review, #3282).
fn place_at(words: &[Token], at: usize) -> Option<(Place, usize)> {
    let word = |index: usize| words.get(index).map(|token| token.word.as_str());
    let mut j = at;
    let led = matches!(word(j), Some("at" | "on" | "in" | "to"));
    if led {
        j += 1;
    }
    let bare = word(j) != Some("the");
    if !bare {
        j += 1;
    } else if led {
        // "in deploy", "on save": not a place.
        return None;
    }
    let side = |index: usize| match word(index) {
        Some("left") => Some(false),
        Some("right") => Some(true),
        _ => None,
    };
    let (place, next) = match word(j)? {
        "top" => match side(j + 1) {
            Some(false) => (Place::TopLeft, j + 2),
            Some(true) => (Place::TopRight, j + 2),
            None => (Place::Top, j + 1),
        },
        "bottom" => match side(j + 1) {
            Some(false) => (Place::BottomLeft, j + 2),
            Some(true) => (Place::BottomRight, j + 2),
            None => (Place::Bottom, j + 1),
        },
        "left" => (Place::Left, j + 1),
        "right" => (Place::Right, j + 1),
        "middle" | "center" | "centre" => (Place::Middle, j + 1),
        _ => return None,
    };
    // "the top left corner", "the left side".
    let named_part = matches!(word(next), Some("corner" | "side" | "edge"));
    let corner = matches!(
        place,
        Place::TopLeft | Place::TopRight | Place::BottomLeft | Place::BottomRight
    );
    if bare && !named_part && !corner {
        return None;
    }
    let next = if named_part { next + 1 } else { next };
    Some((place, next))
}

/// Plan 274 S4: a name at `at`: "the <words> button|link|line|error|tab|
/// field", "the error", "where it says <words>", "line <n>", each with an
/// optional place after it. The query and the index after the phrase.
fn name_at(words: &[Token], at: usize) -> Option<(NameQuery, usize)> {
    let word = |index: usize| words.get(index).map(|token| token.word.as_str());
    let mut query = NameQuery::default();
    let mut end;
    match word(at)? {
        "where" if word(at + 1) == Some("it") && matches!(word(at + 2), Some("says" | "said")) => {
            end = at + 3;
            while end < words.len()
                && query.words.len() < MAX_NAME_WORDS
                && !ends_a_quote(&words[end].word)
                && place_at(words, end).is_none()
            {
                let folded = crate::say_point_match::fold(&words[end].word);
                if !folded.is_empty() {
                    query.words.push(folded);
                }
                end += 1;
            }
            if query.words.is_empty() {
                return None;
            }
        }
        "line" => {
            let number = word(at + 1)?;
            if number.is_empty() || number.len() > 5 || !number.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            query.line_number = number.parse().ok();
            end = at + 2;
        }
        "the" => {
            let kind_at = (at + 1..=at + 1 + MAX_NAME_WORDS)
                .find(|&index| word(index).and_then(NameKind::from_word).is_some())?;
            let kind = word(kind_at).and_then(NameKind::from_word)?;
            let named = &words[at + 1..kind_at];
            if named.iter().any(|token| breaks_a_name(&token.word)) {
                return None;
            }
            query.words = named
                .iter()
                .map(|token| crate::say_point_match::fold(&token.word))
                .filter(|word| !word.is_empty())
                .collect();
            // "the error" names a line that says so; "the button" alone
            // names nothing.
            if query.words.is_empty() && kind != NameKind::Error {
                return None;
            }
            query.kind = Some(kind);
            end = kind_at + 1;
        }
        _ => return None,
    }
    if let Some((place, next)) = place_at(words, end) {
        query.place = Some(place);
        end = next;
    }
    Some((query, end))
}

/// Every Point command in `text`, in the order spoken.
pub fn parse(text: &str) -> Vec<PointPhrase> {
    let words = tokens(text);
    let word = |index: usize| words.get(index).map(|token| token.word.as_str());
    let mut found = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let here = words[i].word.as_str();
        // Clears first: "never mind" must not read as a negation.
        match (here, word(i + 1)) {
            ("never", Some("mind")) | ("nevermind", _) => {
                found.push(PointPhrase {
                    command: PointCommand::Clear,
                    anchor: words[i].start,
                });
                i += if here == "never" { 2 } else { 1 };
                continue;
            }
            ("clear", Some("that")) => {
                found.push(PointPhrase {
                    command: PointCommand::Clear,
                    anchor: words[i].start,
                });
                i += 2;
                continue;
            }
            ("clear", Some("the"))
                if matches!(word(i + 2), Some("circle" | "highlight" | "mark" | "zoom")) =>
            {
                found.push(PointPhrase {
                    command: PointCommand::Clear,
                    anchor: words[i].start,
                });
                i += 3;
                continue;
            }
            _ => {}
        }
        if negated(&words, i) {
            i += 1;
            continue;
        }
        // Look words: circle|highlight|zoom (in|into) (on) this|that|here.
        let look = match here {
            "circle" => Some(PointLook::Circle),
            "highlight" => Some(PointLook::Highlight),
            "zoom" => Some(PointLook::Zoom),
            _ => None,
        };
        if let Some(look) = look {
            let mut j = i + 1;
            if look == PointLook::Zoom && matches!(word(j), Some("in" | "into")) {
                j += 1;
            }
            if matches!(word(j), Some("on")) {
                j += 1;
            }
            if let Some(target) = word(j)
                && is_target(target)
                && !(target == "that" && conjunction_follows(word(j + 1)))
            {
                found.push(PointPhrase {
                    command: PointCommand::Point(Some(look)),
                    anchor: words[j].start,
                });
                i = j + 1;
                continue;
            }
            // "highlight the error", "zoom in on line 40".
            if let Some((query, next)) = name_at(&words, j) {
                found.push(PointPhrase {
                    command: PointCommand::Name {
                        query,
                        look: Some(look),
                    },
                    anchor: words[j].start,
                });
                i = next;
                continue;
            }
        }
        // look at this|that
        if here == "look"
            && word(i + 1) == Some("at")
            && matches!(word(i + 2), Some("this" | "that"))
        {
            found.push(PointPhrase {
                command: PointCommand::Point(None),
                anchor: words[i + 2].start,
            });
            i += 3;
            continue;
        }
        // see this | check this|that out
        if here == "see"
            && word(i + 1) == Some("this")
            && !matches!(word(i + 2), Some("is" | "was" | "isn't" | "means"))
        {
            found.push(PointPhrase {
                command: PointCommand::Point(None),
                anchor: words[i + 1].start,
            });
            i += 2;
            continue;
        }
        if here == "check"
            && matches!(word(i + 1), Some("this" | "that"))
            && word(i + 2) == Some("out")
        {
            found.push(PointPhrase {
                command: PointCommand::Point(None),
                anchor: words[i + 1].start,
            });
            i += 3;
            continue;
        }
        // right here | over here
        if matches!(here, "right" | "over") && word(i + 1) == Some("here") {
            found.push(PointPhrase {
                command: PointCommand::Point(None),
                anchor: words[i + 1].start,
            });
            i += 2;
            continue;
        }
        // this one|button|line|error|thing
        if here == "this"
            && matches!(
                word(i + 1),
                Some("one" | "button" | "line" | "error" | "thing")
            )
        {
            found.push(PointPhrase {
                command: PointCommand::Point(None),
                anchor: words[i].start,
            });
            i += 2;
            continue;
        }
        // Plan 274 S4: names ("the Save button", "line 40").
        if let Some((query, next)) = name_at(&words, i) {
            found.push(PointPhrase {
                command: PointCommand::Name { query, look: None },
                anchor: words[i].start,
            });
            i = next;
            continue;
        }
        i += 1;
    }
    found
}

/// Where in an utterance a word was said, as seconds on the utterance's
/// timeline: the gateway stream gives a start per utterance, not per word,
/// so the word's time is estimated by its position in the text (characters
/// over duration). `end` before `start` is read as a zero-length utterance.
pub fn estimate_word_offset(start: f64, end: f64, text: &str, anchor: usize) -> f64 {
    let total = text.chars().count();
    if total == 0 || end.partial_cmp(&start) != Some(std::cmp::Ordering::Greater) {
        return start;
    }
    let before = text
        .get(..anchor.min(text.len()))
        .map_or(0, |head| head.chars().count());
    start + (end - start) * (before as f64 / total as f64)
}

// ---------------------------------------------------------------------------
// Pointer history
// ---------------------------------------------------------------------------

/// Where the pointer was at a spoken moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerAt {
    Found(SourcePoint),
    /// The moment is older than the history: too late to mean anything.
    TooLate,
    /// No sample near it (the pointer was off the screen, or no history).
    Unknown,
}

/// The last [`HISTORY_SPAN`] of pointer samples, oldest first.
#[derive(Debug, Default, Clone)]
pub struct PointerHistory {
    samples: VecDeque<(Instant, SourcePoint)>,
}

fn distance(a: Instant, b: Instant) -> Duration {
    if a > b { a - b } else { b - a }
}

impl PointerHistory {
    /// Add a sample, at most one per [`SAMPLE_EVERY`], dropping what is
    /// older than the span.
    pub fn push(&mut self, at: Instant, point: SourcePoint) {
        if let Some((last, _)) = self.samples.back()
            && at.saturating_duration_since(*last) < SAMPLE_EVERY
        {
            return;
        }
        self.samples.push_back((at, point));
        while self.samples.len() > HISTORY_CAPACITY
            || self
                .samples
                .front()
                .is_some_and(|(first, _)| at.saturating_duration_since(*first) > HISTORY_SPAN)
        {
            self.samples.pop_front();
        }
    }

    /// Whether the history wants a sample at `at` (the render loop asks
    /// before reading the pointer, so most ticks at 60 fps read nothing).
    pub fn wants_sample(&self, at: Instant) -> bool {
        self.samples
            .back()
            .is_none_or(|(last, _)| at.saturating_duration_since(*last) >= SAMPLE_EVERY)
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// The newest sample (plan 274 S4: a name's tie-break).
    pub fn latest(&self) -> Option<SourcePoint> {
        self.samples.back().map(|(_, point)| *point)
    }

    #[cfg(test)]
    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    /// The pointer at `when`, judged at `now`.
    pub fn at(&self, when: Instant, now: Instant) -> PointerAt {
        if now.saturating_duration_since(when) > HISTORY_SPAN {
            return PointerAt::TooLate;
        }
        self.samples
            .iter()
            .map(|(at, point)| (distance(*at, when), *point))
            .min_by_key(|(gap, _)| *gap)
            .filter(|(gap, _)| *gap <= MATCH_WINDOW)
            .map_or(PointerAt::Unknown, |(_, point)| PointerAt::Found(point))
    }
}

// ---------------------------------------------------------------------------
// The mark
// ---------------------------------------------------------------------------

/// One mark on the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointMark {
    pub id: u64,
    pub point: SourcePoint,
    pub look: PointLook,
    pub hold: Duration,
    pub started_at: Instant,
    /// Reduce Motion: no ease in, no fade.
    pub instant: bool,
    /// Which capture the mark was made on (plan 274 S3): the scene's base
    /// source, noted on the first tick after it is placed. A scene that
    /// shows another screen ends the mark; one that shows the same screen
    /// keeps it.
    pub source: Option<u64>,
    /// Plan 274 S4: a named thing's size, in the source's fractions, centred
    /// on `point`; `None` for a mark at the pointer.
    pub size: Option<(f64, f64)>,
}

impl PointMark {
    /// Whether the mark is still holding at `now` (before its fade).
    pub fn holding_at(&self, now: Instant) -> bool {
        let t = now.saturating_duration_since(self.started_at);
        if self.instant {
            t < self.hold
        } else {
            t < EASE_IN + self.hold
        }
    }

    /// The mark's opacity at `now`: 0 to 1, eased in, held, faded out.
    /// `None` once it has gone.
    pub fn opacity_at(&self, now: Instant) -> Option<f32> {
        let t = now.saturating_duration_since(self.started_at);
        if self.instant {
            return (t < self.hold).then_some(1.0);
        }
        if t < EASE_IN {
            return Some(ease_out(t.as_secs_f64() / EASE_IN.as_secs_f64()) as f32);
        }
        let held = EASE_IN + self.hold;
        if t < held {
            return Some(1.0);
        }
        let fading = t - held;
        (fading < FADE_OUT).then(|| (1.0 - fading.as_secs_f64() / FADE_OUT.as_secs_f64()) as f32)
    }

    /// When the mark is gone.
    #[cfg(test)]
    pub fn ends_at(&self) -> Instant {
        if self.instant {
            self.started_at + self.hold
        } else {
            self.started_at + EASE_IN + self.hold + FADE_OUT
        }
    }
}

/// `ease_out_cubic`: a quick start and a soft landing.
fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Clamp a requested hold; a zero or missing one is the default.
pub fn clamp_hold(hold_ms: u32) -> Duration {
    if hold_ms == 0 {
        return DEFAULT_HOLD;
    }
    Duration::from_millis(u64::from(hold_ms)).clamp(MIN_HOLD, MAX_HOLD)
}

// ---------------------------------------------------------------------------
// The control
// ---------------------------------------------------------------------------

/// What the creator chose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointSettings {
    pub enabled: bool,
    pub look: PointLook,
    pub hold: Duration,
    pub reduce_motion: bool,
    /// The cloud AI consent the app last sent (voice only).
    pub consent: bool,
    /// Plan 274 S4: names too, or pointing phrases only.
    pub listen: PointListen,
}

impl Default for PointSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            look: PointLook::Circle,
            hold: DEFAULT_HOLD,
            reduce_motion: false,
            consent: false,
            listen: PointListen::Pointing,
        }
    }
}

impl PointSettings {
    /// `params` applied over these settings.
    pub fn with(self, params: &PointSetParams) -> Self {
        Self {
            enabled: params.enabled.unwrap_or(self.enabled),
            look: params.look.unwrap_or(self.look),
            hold: params.hold_ms.map_or(self.hold, clamp_hold),
            reduce_motion: params.reduce_motion.unwrap_or(self.reduce_motion),
            consent: params.consent.unwrap_or(self.consent),
            listen: params.listen.unwrap_or(self.listen),
        }
    }
}

/// The consent `point.set` keeps: none while signed out (Neon review,
/// #3279). Consent is the signed-in account's; a client that hands its
/// settings over again after a sign-out must not give it back before the
/// next sign-in, which syncs again.
pub fn consent_to_store(consent: Option<bool>, signed_in: bool) -> Option<bool> {
    if signed_in {
        consent
    } else {
        consent.map(|_| false)
    }
}

/// What decides whether a mark can show: the program scene, Hide screen, a
/// takeover on air, a performance check, and whether the pointer can be
/// placed on what the scene captures (always with the debug pointer).
#[derive(Debug, Clone, Copy)]
pub struct PointWorld<'a> {
    pub scene: Option<&'a Scene>,
    pub hidden: bool,
    pub takeover: bool,
    pub benchmark: bool,
    pub pointer: PointerPlatform,
}

/// Why a mark can't show right now, if it can't.
pub fn unavailable_reason(world: PointWorld<'_>) -> Option<&'static str> {
    if world.benchmark {
        Some(BENCHMARK_REASON)
    } else if world.hidden {
        Some(HIDDEN_REASON)
    } else if world.takeover {
        Some(TAKEOVER_REASON)
    } else if world.scene.and_then(base_source_index).is_none() {
        Some(NO_SCREEN_REASON)
    } else {
        match world.pointer {
            PointerPlatform::Readable => None,
            PointerPlatform::SharedWindow => Some(SHARED_WINDOW_REASON),
            // The app names Wayland itself.
            PointerPlatform::Wayland | PointerPlatform::Unsupported => Some(PLATFORM_REASON),
        }
    }
}

/// Which capture a scene's base source is: its kind and device, so two
/// scenes that show the same screen (each with its own source id) match.
fn mark_source_key(scene: Option<&Scene>) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let scene = scene?;
    let source = &scene.sources[base_source_index(scene)?];
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // No allocation per tick (Neon review, #3280).
    std::mem::discriminant(&source.kind).hash(&mut hasher);
    source.device_id.hash(&mut hasher);
    Some(hasher.finish())
}

/// What happened to a heard phrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    Marked,
    Cleared,
    /// The pointing word is older than the history.
    TooLate,
    /// No pointer sample near the spoken moment.
    NoPointer,
    /// Point is off, or nothing to clear.
    Ignored,
}

#[derive(Debug, Default)]
struct PointState {
    settings: PointSettings,
    mark: Option<PointMark>,
    next_id: u64,
    history: PointerHistory,
    /// The Point here key, waiting for the next tick to read the pointer.
    pending_key: Option<Option<PointLook>>,
    hearing: PointHearing,
    /// The mark the last tick drew, which clients heard of.
    reported_mark: Option<u64>,
    /// Why a mark can't show, as clients last heard it (`Some(None)`: it
    /// can; `None` before anyone asked).
    reported_reason: Option<Option<&'static str>>,
}

impl PointState {
    fn status(&self, reason: Option<&'static str>, now: Instant) -> PointStatus {
        PointStatus {
            enabled: self.settings.enabled,
            look: self.settings.look,
            hold_ms: self.settings.hold.as_millis() as u32,
            reduce_motion: self.settings.reduce_motion,
            available: reason.is_none(),
            unavailable_reason: reason.map(str::to_string),
            marking: self.mark.is_some_and(|mark| mark.opacity_at(now).is_some()),
            hearing: self.hearing.clone(),
            listen: self.settings.listen,
            names_available: crate::say_point_ocr::available(),
        }
    }
}

/// Point's settings, its one mark and the pointer history, shared by the
/// RPCs, the listening and the render loop.
#[derive(Debug, Default)]
pub struct PointControl {
    state: StdMutex<PointState>,
}

/// What one render tick asks of the control.
pub struct PointTick<'a> {
    pub world: PointWorld<'a>,
    pub selection: Option<&'a SourceSelection>,
    /// The debug pointer (`test.focusZoom.pointer`), which replaces the
    /// real one.
    pub pointer_override: Option<SourcePoint>,
    /// A recording, stream or Clips ring holds the run. The history samples
    /// only then (plan 274: "while the feature is on and a session runs");
    /// the Point here key reads the pointer whenever it is pressed.
    pub capturing: bool,
    pub now: Instant,
}

/// One tick's mark, as the compositor draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointFrame {
    pub id: u64,
    pub point: SourcePoint,
    /// Plan 274 S4: a named thing's size in the source's fractions.
    pub size: Option<(f64, f64)>,
    pub look: PointLook,
    pub opacity: f32,
}

/// The tick's answer: the mark to draw, and whether a mark came, went or
/// took another's place (so the caller tells the app, for its "Pointing"
/// chip and to take the last private line away).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PointTickResult {
    pub frame: Option<PointFrame>,
    pub marking_changed: bool,
    /// A Zoom-look mark went with the screen it was on (another screen, Hide
    /// screen, a takeover, a check): the zoom it began ends at once rather
    /// than easing out over the new picture (Neon review, #3280).
    pub zoom_cut: bool,
}

impl PointControl {
    fn lock(&self) -> std::sync::MutexGuard<'_, PointState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn settings(&self) -> PointSettings {
        self.lock().settings
    }

    /// Store new settings; turning Point off drops the history (and any
    /// mark a voice placed stays until it fades).
    pub fn set(&self, params: &PointSetParams) -> PointSettings {
        let mut state = self.lock();
        state.settings = state.settings.with(params);
        if !state.settings.enabled {
            state.history.clear();
        }
        state.settings
    }

    pub fn set_hearing(&self, hearing: PointHearing) -> bool {
        let mut state = self.lock();
        let changed = state.hearing != hearing;
        state.hearing = hearing;
        changed
    }

    /// The Point here key: the next tick marks where the pointer is then.
    pub fn press(&self, look: Option<PointLook>) {
        self.lock().pending_key = Some(look);
    }

    /// Remove the mark now. Whether there was one.
    pub fn clear(&self) -> bool {
        let mut state = self.lock();
        state.pending_key = None;
        state.mark.take().is_some()
    }

    fn place(
        state: &mut PointState,
        point: SourcePoint,
        size: Option<(f64, f64)>,
        look: Option<PointLook>,
        now: Instant,
    ) {
        state.next_id = state.next_id.wrapping_add(1);
        state.mark = Some(PointMark {
            id: state.next_id,
            point,
            look: look.unwrap_or(state.settings.look),
            hold: state.settings.hold,
            started_at: now,
            instant: state.settings.reduce_motion,
            source: None,
            size,
        });
    }

    /// Plan 274 S4: where the pointer was last seen, to break a tie between
    /// two equal matches for a name.
    pub fn latest_pointer(&self) -> Option<SourcePoint> {
        self.lock().history.latest()
    }

    /// Plan 274 S4: whether a name heard now is looked for: Point on and
    /// listening for names.
    pub fn names_wanted(&self) -> bool {
        let settings = self.lock().settings;
        settings.enabled && settings.listen == PointListen::PointingAndNames
    }

    /// Plan 274 S4: the one place a name found on screen, as a box in the
    /// source's fractions, marked in `look` (or the chosen look). The mark
    /// belongs to the screen on air at the next tick, as a heard phrase's
    /// does.
    pub fn mark_named(&self, rect: FracRect, look: Option<PointLook>, now: Instant) -> Heard {
        let mut state = self.lock();
        if !state.settings.enabled || state.settings.listen != PointListen::PointingAndNames {
            return Heard::Ignored;
        }
        let (x, y) = rect.centre();
        Self::place(
            &mut state,
            SourcePoint { x, y },
            Some((rect.w, rect.h)),
            look,
            now,
        );
        Heard::Marked
    }

    /// Where the mark on air is, on the screen.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn mark_point(&self) -> Option<SourcePoint> {
        self.lock().mark.map(|mark| mark.point)
    }

    /// Plan 274 S3: the spot Focus zoom holds while a Zoom-look mark holds
    /// (the compositor asks before the zoom's tick). Nothing once it fades.
    pub fn zoom_target(&self, now: Instant) -> Option<crate::focus_zoom::FocusZoomTarget> {
        let mark = self.lock().mark?;
        (mark.look == PointLook::Zoom && mark.holding_at(now)).then_some(
            crate::focus_zoom::FocusZoomTarget {
                point: mark.point,
                instant: mark.instant,
            },
        )
    }

    /// A phrase heard by the listening, its pointing word said at `said_at`.
    /// The caller has already checked the voice gates.
    pub fn hear(&self, command: PointCommand, said_at: Instant, now: Instant) -> Heard {
        let mut state = self.lock();
        if !state.settings.enabled {
            return Heard::Ignored;
        }
        match command {
            PointCommand::Clear => {
                if state
                    .mark
                    .is_some_and(|mark| mark.opacity_at(now).is_some())
                {
                    state.mark = None;
                    Heard::Cleared
                } else {
                    Heard::Ignored
                }
            }
            PointCommand::Point(look) => match state.history.at(said_at, now) {
                PointerAt::Found(point) => {
                    Self::place(&mut state, point, None, look, now);
                    Heard::Marked
                }
                PointerAt::TooLate => Heard::TooLate,
                PointerAt::Unknown => Heard::NoPointer,
            },
            // A name is looked for on screen first (`say_point_find`), then
            // marked with [`Self::mark_named`].
            PointCommand::Name { .. } => Heard::Ignored,
        }
    }

    /// Advance one tick. `read_pointer` is called only while Point is on and
    /// the history wants a sample, or while the key waits; never while the
    /// debug pointer is set, and never while a mark can't show.
    pub fn tick(
        &self,
        tick: PointTick<'_>,
        read_pointer: impl FnOnce(&SourceSelection) -> Option<SourcePoint>,
    ) -> PointTickResult {
        let mut state = self.lock();
        let was_marked = state.reported_mark;
        let now = tick.now;
        if unavailable_reason(PointWorld {
            // The pointer check is the key's alone; the rest end a mark.
            pointer: PointerPlatform::Readable,
            ..tick.world
        })
        .is_some()
        {
            // Hide screen, a takeover, a check or a scene with no screen:
            // the mark goes in this tick, the key is dropped, and nothing
            // is sampled (the hidden screen is never pointed at).
            let zoom_cut = state
                .mark
                .take()
                .is_some_and(|mark| mark.look == PointLook::Zoom);
            state.pending_key = None;
            state.history.clear();
            state.reported_mark = None;
            return PointTickResult {
                frame: None,
                marking_changed: was_marked.is_some(),
                zoom_cut,
            };
        }
        // Plan 274 S3: a mark belongs to the capture it was made on. A
        // scene that shows the same screen keeps it (and a zoom on it); one
        // that shows another screen ends it.
        let source = mark_source_key(tick.world.scene);
        let mut zoom_cut = false;
        if let Some(mark) = state.mark
            && mark.source.is_some()
            && mark.source != source
        {
            zoom_cut = mark.look == PointLook::Zoom;
            state.mark = None;
        }
        if !tick.capturing {
            // Nothing can be said into a session: keep no pointer history.
            state.history.clear();
        }
        let sampling = state.settings.enabled && tick.capturing;
        let wants = state.pending_key.is_some() || (sampling && state.history.wants_sample(now));
        if wants {
            let pointer = match tick.pointer_override {
                Some(point) => Some(point),
                None => tick.selection.and_then(read_pointer),
            };
            if let Some(point) = pointer
                && sampling
            {
                state.history.push(now, point);
            }
            if let Some(look) = state.pending_key.take()
                && let Some(point) = pointer
            {
                Self::place(&mut state, point, None, look, now);
            }
        }
        // A mark placed since the last tick (the key just now, or a phrase
        // heard between ticks) belongs to the screen on air now.
        if let Some(mark) = state.mark.as_mut()
            && mark.source.is_none()
        {
            mark.source = source;
        }
        let frame = state.mark.and_then(|mark| {
            mark.opacity_at(now).map(|opacity| PointFrame {
                id: mark.id,
                point: mark.point,
                size: mark.size,
                look: mark.look,
                opacity,
            })
        });
        if frame.is_none() {
            state.mark = None;
        }
        state.reported_mark = frame.map(|frame| frame.id);
        PointTickResult {
            frame,
            marking_changed: was_marked != state.reported_mark,
            zoom_cut,
        }
    }

    /// Sign-out is a privacy boundary (Neon review, #3278): the consent the
    /// signed-out account gave, the pointer history, the hearing and the
    /// mark all go. Point's own on/look/hold stay (they are the computer's,
    /// like Focus zoom's). Whether anything changed.
    pub fn purge_for_sign_out(&self) -> bool {
        let mut state = self.lock();
        let changed = state.settings.consent
            || state.mark.is_some()
            || state.hearing != PointHearing::default();
        state.settings.consent = false;
        state.history.clear();
        state.hearing = PointHearing::default();
        state.mark = None;
        state.pending_key = None;
        changed
    }

    /// Whether a mark is up now.
    #[cfg(test)]
    pub fn marking(&self, now: Instant) -> bool {
        self.lock()
            .mark
            .is_some_and(|mark| mark.opacity_at(now).is_some())
    }

    /// The status as clients see it.
    pub fn status(&self, world: PointWorld<'_>, now: Instant) -> PointStatus {
        let mut state = self.lock();
        let reason = unavailable_reason(world);
        // Whoever asked first heard this one, so the next one is told. A
        // later answer to one client leaves it: the others still wait.
        state.reported_reason.get_or_insert(reason);
        state.status(reason, now)
    }

    /// Tell every client the status. Like every `point.changed`, it is sent
    /// (`emit`) while the state is locked, so an older one never lands last
    /// (Neon review, #3337).
    pub fn tell(
        &self,
        world: PointWorld<'_>,
        now: Instant,
        emit: impl FnOnce(&PointStatus),
    ) -> PointStatus {
        let mut state = self.lock();
        let reason = unavailable_reason(world);
        state.reported_reason = Some(reason);
        let status = state.status(reason, now);
        emit(&status);
        status
    }

    /// Tell clients a new reason a mark can't show right away, as Focus zoom
    /// does: a tick may never come while no run draws (lab check: a window
    /// was shared and the app still said the scene had none). Everything
    /// that changes the reason calls this with the runtime locked, and
    /// nothing else tells one: a tick's world can be a moment old.
    pub fn settle(&self, world: PointWorld<'_>, now: Instant, emit: impl FnOnce(&PointStatus)) {
        let mut state = self.lock();
        let reason = unavailable_reason(world);
        // No client has asked yet: nothing to correct.
        if state.reported_reason.is_none_or(|told| told == reason) {
            return;
        }
        state.reported_reason = Some(reason);
        emit(&state.status(reason, now));
    }

    /// Tell clients a tick's mark came, went or took another's place, with
    /// the reason they last heard and never the tick's own.
    pub fn tell_mark(&self, world: PointWorld<'_>, now: Instant, emit: impl FnOnce(&PointStatus)) {
        let state = self.lock();
        let reason = state
            .reported_reason
            .unwrap_or_else(|| unavailable_reason(world));
        emit(&state.status(reason, now));
    }

    #[cfg(test)]
    pub fn push_pointer_for_test(&self, at: Instant, point: SourcePoint) {
        self.lock().history.push(at, point);
    }

    #[cfg(test)]
    pub fn history_len(&self) -> usize {
        self.lock().history.sample_count()
    }
}

/// When a phrase's pointing word was said, as an `Instant`: the word's
/// offset and the audio timeline's position now are on the same timeline,
/// so the word was said `now_offset - word_offset` seconds ago.
pub fn said_at(now: Instant, now_offset: f64, word_offset: f64) -> Instant {
    let ago = (now_offset - word_offset).max(0.0);
    if !ago.is_finite() {
        return now;
    }
    now.checked_sub(Duration::from_secs_f64(ago.min(3_600.0)))
        .unwrap_or(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{SceneSource, SceneSourceKind, SceneTransform};

    fn fired(text: &str) -> Vec<(PointCommand, String)> {
        parse(text)
            .into_iter()
            .map(|phrase| {
                let word: String = text[phrase.anchor..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '\'')
                    .collect();
                (phrase.command, word.to_lowercase())
            })
            .collect()
    }

    const P: PointCommand = PointCommand::Point(None);
    const CIRCLE: PointCommand = PointCommand::Point(Some(PointLook::Circle));
    const HIGHLIGHT: PointCommand = PointCommand::Point(Some(PointLook::Highlight));
    const ZOOM: PointCommand = PointCommand::Point(Some(PointLook::Zoom));
    const CLEAR: PointCommand = PointCommand::Clear;

    /// The grammar table: each phrase and the one command it gives (with
    /// the word it anchors on), or none.
    #[test]
    fn the_grammar_table() {
        let table: &[(&str, Option<(PointCommand, &str)>)] = &[
            // Pointing phrases.
            ("look at this", Some((P, "this"))),
            ("Look at this.", Some((P, "this"))),
            ("okay, look at this error", Some((P, "this"))),
            ("look at that", Some((P, "that"))),
            ("Look at that!", Some((P, "that"))),
            ("so look at this one here", Some((P, "this"))),
            ("this one", Some((P, "this"))),
            ("click this button", Some((P, "this"))),
            ("this line is the bug", Some((P, "this"))),
            ("see this error", Some((P, "this"))),
            ("this thing keeps failing", Some((P, "this"))),
            ("right here", Some((P, "here"))),
            ("it's right here.", Some((P, "here"))),
            ("over here", Some((P, "here"))),
            ("and over here we have the logs", Some((P, "here"))),
            ("see this", Some((P, "this"))),
            ("do you see this?", Some((P, "this"))),
            ("check this out", Some((P, "this"))),
            ("Check that out.", Some((P, "that"))),
            ("Sidekick, look at this", Some((P, "this"))),
            ("sidekick look at that", Some((P, "that"))),
            ("LOOK AT THIS", Some((P, "this"))),
            ("look   at\tthis", Some((P, "this"))),
            // Look words.
            ("circle this", Some((CIRCLE, "this"))),
            ("circle that", Some((CIRCLE, "that"))),
            ("circle here", Some((CIRCLE, "here"))),
            ("highlight this", Some((HIGHLIGHT, "this"))),
            ("highlight that one", Some((HIGHLIGHT, "that"))),
            ("zoom in on this", Some((ZOOM, "this"))),
            ("zoom in on that", Some((ZOOM, "that"))),
            ("zoom on this", Some((ZOOM, "this"))),
            ("zoom into this", Some((ZOOM, "this"))),
            ("zoom in here", Some((ZOOM, "here"))),
            ("let's zoom in on this function", Some((ZOOM, "this"))),
            ("Sidekick, circle this", Some((CIRCLE, "this"))),
            // Clears.
            ("never mind", Some((CLEAR, "never"))),
            ("Never mind.", Some((CLEAR, "never"))),
            ("nevermind", Some((CLEAR, "nevermind"))),
            ("clear that", Some((CLEAR, "clear"))),
            ("clear the circle", Some((CLEAR, "clear"))),
            ("clear the highlight", Some((CLEAR, "clear"))),
            ("clear the mark", Some((CLEAR, "clear"))),
            ("oh never mind, it's fine", Some((CLEAR, "never"))),
            // Near misses that must not fire.
            ("this is fine", None),
            ("here we go", None),
            ("look at the time", None),
            ("okay", None),
            ("okay, notice how it builds", None),
            ("ok so", None),
            ("I think this works", None),
            ("that's it", None),
            ("we're here today", None),
            ("look here", None),
            ("looking at this", None),
            ("I'll circle back to this", None),
            ("highlight that this matters", None),
            ("highlight that the build failed", None),
            ("zoom out", None),
            ("zoom in", None),
            ("don't look at this", None),
            ("never look at that", None),
            ("you see this is why", None),
            ("check this", None),
            ("clear the cache", None),
            ("clear it", None),
            ("mind the gap", None),
            ("these ones", None),
            ("", None),
        ];
        assert!(table.len() >= 60, "{} phrases", table.len());
        for (text, expected) in table {
            let got = fired(text);
            let expected: Vec<(PointCommand, String)> = expected
                .iter()
                .map(|(command, word)| (command.clone(), (*word).to_string()))
                .collect();
            assert_eq!(got, expected, "{text:?}");
        }
    }

    #[test]
    fn two_commands_in_one_utterance_come_in_order() {
        let got = fired("look at this, no wait, never mind, over here");
        assert_eq!(
            got,
            vec![
                (P, "this".to_string()),
                (CLEAR, "never".to_string()),
                (P, "here".to_string())
            ]
        );
    }

    fn name(words: &[&str], kind: Option<NameKind>, place: Option<Place>) -> NameQuery {
        NameQuery {
            words: words.iter().map(|word| word.to_string()).collect(),
            kind,
            line_number: None,
            place,
        }
    }

    fn line_no(number: u32) -> NameQuery {
        NameQuery {
            line_number: Some(number),
            ..NameQuery::default()
        }
    }

    /// Plan 274 S4: the names table, each phrase and the one name it
    /// gives (with its look word, if any, and the word it anchors on).
    #[test]
    fn the_names_table() {
        use NameKind::{Button, Error, Field, Link, Tab};
        let named = |query: NameQuery, look: Option<PointLook>| PointCommand::Name { query, look };
        let table: Vec<(&str, Option<(PointCommand, &str)>)> = vec![
            (
                "the Save button",
                Some((named(name(&["save"], Some(Button), None), None), "the")),
            ),
            (
                "click the save button.",
                Some((named(name(&["save"], Some(Button), None), None), "the")),
            ),
            (
                "the save button at the bottom",
                Some((
                    named(name(&["save"], Some(Button), Some(Place::Bottom)), None),
                    "the",
                )),
            ),
            (
                "the deploy button in the bottom right corner",
                Some((
                    named(
                        name(&["deploy"], Some(Button), Some(Place::BottomRight)),
                        None,
                    ),
                    "the",
                )),
            ),
            (
                "the error",
                Some((named(name(&[], Some(Error), None), None), "the")),
            ),
            (
                "the error at the bottom",
                Some((
                    named(name(&[], Some(Error), Some(Place::Bottom)), None),
                    "the",
                )),
            ),
            (
                "the mismatched types error",
                Some((
                    named(name(&["mismatched", "types"], Some(Error), None), None),
                    "the",
                )),
            ),
            (
                "highlight the error",
                Some((
                    named(name(&[], Some(Error), None), Some(PointLook::Highlight)),
                    "the",
                )),
            ),
            ("line 40", Some((named(line_no(40), None), "line"))),
            (
                "zoom in on line 40",
                Some((named(line_no(40), Some(PointLook::Zoom)), "line")),
            ),
            (
                "circle where it says release notes",
                Some((
                    named(
                        name(&["release", "notes"], None, None),
                        Some(PointLook::Circle),
                    ),
                    "where",
                )),
            ),
            (
                "where it says deploy failed and then we retry",
                Some((
                    named(name(&["deploy", "failed"], None, None), None),
                    "where",
                )),
            ),
            (
                "where it said budget on the left",
                Some((
                    named(name(&["budget"], None, Some(Place::Left)), None),
                    "where",
                )),
            ),
            (
                "the docs link",
                Some((named(name(&["docs"], Some(Link), None), None), "the")),
            ),
            (
                "the billing tab",
                Some((named(name(&["billing"], Some(Tab), None), None), "the")),
            ),
            (
                "the project name field",
                Some((
                    named(name(&["project", "name"], Some(Field), None), None),
                    "the",
                )),
            ),
            // A bare one-word place is talk (Neon review, #3282); a bare
            // corner, or a part word after it, is a place.
            (
                "the save button, right?",
                Some((named(name(&["save"], Some(Button), None), None), "the")),
            ),
            ("line 40 top", Some((named(line_no(40), None), "line"))),
            (
                "where it says top",
                Some((named(name(&["top"], None, None), None), "where")),
            ),
            (
                "the save button top right",
                Some((
                    named(name(&["save"], Some(Button), Some(Place::TopRight)), None),
                    "the",
                )),
            ),
            (
                "the save button left side",
                Some((
                    named(name(&["save"], Some(Button), Some(Place::Left)), None),
                    "the",
                )),
            ),
            // Not names.
            ("the button", None),
            ("the next line", None),
            ("the first error", None),
            ("the other button", None),
            ("line forty", None),
            ("line 123456", None),
            ("on the line", None),
            ("the line", None),
            ("where it says", None),
            ("the build is slow", None),
            ("highlight the", None),
        ];
        for (text, expected) in table {
            let got = fired(text);
            let expected: Vec<(PointCommand, String)> = expected
                .into_iter()
                .map(|(command, word)| (command, word.to_string()))
                .collect();
            assert_eq!(got, expected, "{text:?}");
        }
    }

    #[test]
    fn a_name_and_a_point_in_one_utterance_both_fire() {
        let got = fired("look at this, and then the deploy button");
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0], (P, "this".to_string()));
        assert!(got[1].0.is_name());
        assert!(!got[0].0.is_name());
    }

    #[test]
    fn a_marker_command_is_not_a_point() {
        // "Sidekick, mark this" belongs to the voice markers.
        assert!(parse("sidekick mark this").is_empty());
        assert!(parse("sidekick, mark here").is_empty());
    }

    #[test]
    fn the_word_time_is_its_place_in_the_utterance() {
        let text = "okay look at this";
        let anchor = text.find("this").unwrap();
        let offset = estimate_word_offset(10.0, 12.0, text, anchor);
        assert!(
            (offset - (10.0 + 2.0 * 13.0 / 17.0)).abs() < 1e-9,
            "{offset}"
        );
        assert_eq!(estimate_word_offset(5.0, 5.0, text, anchor), 5.0);
        assert_eq!(estimate_word_offset(5.0, 4.0, text, anchor), 5.0);
        assert_eq!(estimate_word_offset(5.0, 6.0, "", 0), 5.0);
    }

    #[test]
    fn said_at_maps_the_timeline_onto_now() {
        let now = Instant::now() + Duration::from_secs(10);
        assert_eq!(said_at(now, 20.0, 19.0), now - Duration::from_secs(1));
        // A word "after" now (an estimate past the audio sent) is now.
        assert_eq!(said_at(now, 20.0, 21.0), now);
        assert_eq!(said_at(now, f64::NAN, 1.0), now);
    }

    fn pt(x: f64, y: f64) -> SourcePoint {
        SourcePoint { x, y }
    }

    #[test]
    fn the_history_answers_with_the_nearest_sample() {
        let start = Instant::now();
        let mut history = PointerHistory::default();
        for i in 0..60_u32 {
            history.push(
                start + Duration::from_millis(u64::from(i) * 50),
                pt(f64::from(i) / 100.0, 0.5),
            );
        }
        let now = start + Duration::from_millis(3_000);
        assert_eq!(
            history.at(start + Duration::from_millis(1_010), now),
            PointerAt::Found(pt(0.2, 0.5))
        );
        assert_eq!(
            history.at(start + Duration::from_millis(1_030), now),
            PointerAt::Found(pt(0.21, 0.5))
        );
    }

    #[test]
    fn a_phrase_older_than_the_history_is_too_late() {
        let start = Instant::now();
        let mut history = PointerHistory::default();
        let mut at = start;
        while at < start + Duration::from_secs(20) {
            history.push(at, pt(0.5, 0.5));
            at += Duration::from_millis(33);
        }
        let now = at;
        assert_eq!(
            history.at(now - Duration::from_millis(10_100), now),
            PointerAt::TooLate
        );
        assert!(matches!(
            history.at(now - Duration::from_millis(9_900), now),
            PointerAt::Found(_)
        ));
        // Never more than 10 s of samples.
        assert!(
            history.sample_count() <= 10_000 / 33 + 2,
            "{}",
            history.sample_count()
        );
    }

    #[test]
    fn no_sample_near_the_moment_is_unknown() {
        let start = Instant::now();
        let mut history = PointerHistory::default();
        history.push(start, pt(0.1, 0.1));
        assert_eq!(
            history.at(
                start + Duration::from_millis(500),
                start + Duration::from_secs(1)
            ),
            PointerAt::Unknown
        );
        assert_eq!(
            PointerHistory::default().at(start, start),
            PointerAt::Unknown
        );
    }

    #[test]
    fn the_history_samples_at_thirty_hertz() {
        let start = Instant::now();
        let mut history = PointerHistory::default();
        for i in 0..60_u64 {
            // 60 fps ticks for one second.
            history.push(start + Duration::from_micros(i * 16_667), pt(0.5, 0.5));
        }
        assert!(
            (29..=31).contains(&history.sample_count()),
            "{}",
            history.sample_count()
        );
    }

    fn mark(instant: bool) -> PointMark {
        PointMark {
            id: 1,
            point: pt(0.5, 0.5),
            look: PointLook::Circle,
            hold: DEFAULT_HOLD,
            started_at: Instant::now(),
            instant,
            source: None,
            size: None,
        }
    }

    #[test]
    fn a_mark_eases_in_holds_and_fades() {
        let mark = mark(false);
        let at = |ms: u64| mark.opacity_at(mark.started_at + Duration::from_millis(ms));
        assert_eq!(at(0), Some(0.0));
        let early = at(75).unwrap();
        assert!(early > 0.5 && early < 1.0, "{early}");
        assert_eq!(at(150), Some(1.0));
        assert_eq!(at(3_149), Some(1.0));
        let fading = at(3_300).unwrap();
        assert!(fading > 0.4 && fading < 0.6, "{fading}");
        assert_eq!(at(3_450), None);
        assert_eq!(
            mark.ends_at(),
            mark.started_at + Duration::from_millis(3_450)
        );
    }

    #[test]
    fn reduce_motion_appears_and_disappears() {
        let mark = mark(true);
        let at = |ms: u64| mark.opacity_at(mark.started_at + Duration::from_millis(ms));
        assert_eq!(at(0), Some(1.0));
        assert_eq!(at(2_999), Some(1.0));
        assert_eq!(at(3_000), None);
    }

    #[test]
    fn holds_are_clamped() {
        assert_eq!(clamp_hold(0), DEFAULT_HOLD);
        assert_eq!(clamp_hold(2_000), Duration::from_secs(2));
        assert_eq!(clamp_hold(60_000), MAX_HOLD);
        assert_eq!(clamp_hold(10), MIN_HOLD);
    }

    fn transform() -> SceneTransform {
        SceneTransform {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        }
    }

    fn scene(kind: SceneSourceKind) -> Scene {
        Scene {
            id: "scene".into(),
            name: "Scene".into(),
            sources: vec![SceneSource {
                id: "s".into(),
                name: "s".into(),
                kind,
                device_id: None,
                transform: transform(),
                default_transform: transform(),
                visible: true,
                locked: false,
            }],
            outputs: Vec::new(),
            background: None,
        }
    }

    fn world(scene: &Scene) -> PointWorld<'_> {
        PointWorld {
            scene: Some(scene),
            hidden: false,
            takeover: false,
            benchmark: false,
            pointer: PointerPlatform::Readable,
        }
    }

    fn on() -> PointSetParams {
        PointSetParams {
            enabled: Some(true),
            ..PointSetParams::default()
        }
    }

    fn selection() -> SourceSelection {
        SourceSelection {
            cameras: Vec::new(),
            screen_id: Some("screen:screencapturekit:1".into()),
            window_id: None,
            camera_id: None,
            microphone_id: None,
            test_pattern: false,
        }
    }

    /// Tick the control every 16 ms from `from` to `to` with the pointer at
    /// `point`.
    fn run(
        control: &PointControl,
        scene: &Scene,
        from: Instant,
        to: Instant,
        point: SourcePoint,
    ) -> Instant {
        let mut now = from;
        let sel = selection();
        while now < to {
            control.tick(
                PointTick {
                    world: world(scene),
                    selection: Some(&sel),
                    pointer_override: None,
                    capturing: true,
                    now,
                },
                |_| Some(point),
            );
            now += Duration::from_millis(16);
        }
        now
    }

    #[test]
    fn a_phrase_marks_where_the_pointer_was_when_the_word_was_said() {
        let control = PointControl::default();
        control.set(&on());
        let s = scene(SceneSourceKind::Screen);
        let start = Instant::now();
        // The pointer sits at (0.25, 0.75) for a second, then drifts away.
        let mid = run(
            &control,
            &s,
            start,
            start + Duration::from_secs(1),
            pt(0.25, 0.75),
        );
        let now = run(
            &control,
            &s,
            mid,
            mid + Duration::from_millis(800),
            pt(0.9, 0.1),
        );
        // "this" was said 1.2 s ago, while the pointer was still at rest.
        let heard = control.hear(P, now - Duration::from_millis(1_200), now);
        assert_eq!(heard, Heard::Marked);
        let frame = control
            .tick(
                PointTick {
                    world: world(&s),
                    selection: None,
                    pointer_override: None,
                    capturing: true,
                    now: now + Duration::from_millis(500),
                },
                |_| None,
            )
            .frame
            .expect("a mark");
        assert_eq!(frame.point, pt(0.25, 0.75));
        assert_eq!(frame.look, PointLook::Circle);
        assert_eq!(frame.opacity, 1.0);
    }

    #[test]
    fn a_phrase_that_arrives_too_late_is_dropped() {
        let control = PointControl::default();
        control.set(&on());
        let s = scene(SceneSourceKind::Screen);
        let start = Instant::now();
        let now = run(
            &control,
            &s,
            start,
            start + Duration::from_secs(12),
            pt(0.3, 0.3),
        );
        // Older than the pointer's history: too late.
        assert_eq!(
            control.hear(P, now - Duration::from_millis(10_500), now),
            Heard::TooLate
        );
        assert!(!control.marking(now));
    }

    #[test]
    fn point_off_hears_nothing_and_keeps_no_history() {
        let control = PointControl::default();
        let s = scene(SceneSourceKind::Screen);
        let start = Instant::now();
        let sel = selection();
        let result = control.tick(
            PointTick {
                world: world(&s),
                selection: Some(&sel),
                pointer_override: None,
                capturing: true,
                now: start,
            },
            |_| panic!("no pointer read while Point is off and no key waits"),
        );
        assert_eq!(result, PointTickResult::default());
        assert_eq!(control.hear(P, start, start), Heard::Ignored);
        control.set(&on());
        run(
            &control,
            &s,
            start,
            start + Duration::from_secs(1),
            pt(0.5, 0.5),
        );
        assert!(control.history_len() > 0);
        control.set(&PointSetParams {
            enabled: Some(false),
            ..PointSetParams::default()
        });
        assert_eq!(control.history_len(), 0);
    }

    fn scene_on(id: &str, kind: SceneSourceKind, device: &str) -> Scene {
        let mut scene = scene(kind);
        scene.id = id.into();
        scene.sources[0].id = format!("{id}-source");
        scene.sources[0].device_id = Some(device.into());
        scene
    }

    /// Plan 274 S3: a Zoom-look mark asks Focus zoom for its spot while it
    /// holds, and nothing once it fades. A scene change keeps the mark (and
    /// its zoom) only when the new scene shows the same screen.
    #[test]
    fn a_zoom_mark_holds_its_spot_and_a_new_screen_ends_it() {
        let control = PointControl::default();
        let first = scene_on("a", SceneSourceKind::Screen, "display-1");
        let same = scene_on("b", SceneSourceKind::Screen, "display-1");
        let other = scene_on("c", SceneSourceKind::Screen, "display-2");
        let start = Instant::now();
        let tick = |scene: &Scene, at: Duration| {
            control.tick(
                PointTick {
                    world: world(scene),
                    selection: None,
                    pointer_override: Some(pt(0.3, 0.6)),
                    capturing: true,
                    now: start + at,
                },
                |_| None,
            )
        };
        control.press(Some(PointLook::Zoom));
        assert_eq!(
            tick(&first, Duration::ZERO).frame.unwrap().look,
            PointLook::Zoom
        );
        let target = control.zoom_target(start).expect("zooming");
        assert_eq!(target.point, pt(0.3, 0.6));
        assert!(!target.instant);
        // Another scene of the same screen: the mark and its zoom stay.
        assert!(tick(&same, Duration::from_millis(500)).frame.is_some());
        assert!(
            control
                .zoom_target(start + Duration::from_millis(500))
                .is_some()
        );
        // After the hold, while it fades, the zoom is let go.
        let fading = EASE_IN + DEFAULT_HOLD + Duration::from_millis(100);
        assert!(control.zoom_target(start + fading).is_none());
        // A scene of another screen ends the mark, and with it the zoom.
        control.press(Some(PointLook::Zoom));
        assert!(tick(&first, Duration::from_secs(10)).frame.is_some());
        let result = tick(&other, Duration::from_millis(10_100));
        assert!(result.frame.is_none());
        assert!(result.marking_changed);
        assert!(result.zoom_cut, "the zoom goes with its screen at once");
        assert!(
            control
                .zoom_target(start + Duration::from_millis(10_100))
                .is_none()
        );
        // The key with the Zoom look steers the zoom in the tick it is
        // placed (the compositor asks after Point's tick).
        control.press(Some(PointLook::Zoom));
        assert!(
            control
                .zoom_target(start + Duration::from_millis(10_200))
                .is_none()
        );
        assert!(tick(&other, Duration::from_millis(10_200)).frame.is_some());
        assert!(
            control
                .zoom_target(start + Duration::from_millis(10_200))
                .is_some()
        );
        // Hide screen (any world that ends a mark) cuts it too.
        let hidden = control.tick(
            PointTick {
                world: PointWorld {
                    hidden: true,
                    ..world(&other)
                },
                selection: None,
                pointer_override: Some(pt(0.3, 0.6)),
                capturing: true,
                now: start + Duration::from_millis(10_300),
            },
            |_| None,
        );
        assert!(hidden.zoom_cut);
        // Circle and Highlight marks never zoom, and never cut one.
        control.press(Some(PointLook::Highlight));
        assert!(tick(&first, Duration::from_secs(11)).frame.is_some());
        assert!(
            control
                .zoom_target(start + Duration::from_secs(11))
                .is_none()
        );
        let switched = tick(&other, Duration::from_millis(11_100));
        assert!(switched.frame.is_none());
        assert!(!switched.zoom_cut);
    }

    #[test]
    fn the_key_marks_without_point_on() {
        let control = PointControl::default();
        let s = scene(SceneSourceKind::Window);
        let now = Instant::now();
        control.press(None);
        let sel = selection();
        let result = control.tick(
            PointTick {
                world: world(&s),
                selection: Some(&sel),
                pointer_override: None,
                capturing: true,
                now,
            },
            |_| Some(pt(0.6, 0.4)),
        );
        let frame = result.frame.expect("marked");
        assert_eq!(frame.point, pt(0.6, 0.4));
        assert!(result.marking_changed);
        // The key keeps no history while Point is off.
        assert_eq!(control.history_len(), 0);
    }

    #[test]
    fn the_debug_pointer_replaces_the_real_one() {
        let control = PointControl::default();
        let s = scene(SceneSourceKind::TestPattern);
        control.press(Some(PointLook::Zoom));
        let frame = control
            .tick(
                PointTick {
                    world: world(&s),
                    selection: None,
                    pointer_override: Some(pt(0.25, 0.75)),
                    capturing: true,
                    now: Instant::now(),
                },
                |_| panic!("the override wins"),
            )
            .frame
            .expect("marked");
        assert_eq!(frame.point, pt(0.25, 0.75));
        assert_eq!(frame.look, PointLook::Zoom);
    }

    #[test]
    fn a_second_mark_replaces_the_first() {
        let control = PointControl::default();
        control.set(&on());
        let s = scene(SceneSourceKind::Screen);
        let start = Instant::now();
        let a = run(
            &control,
            &s,
            start,
            start + Duration::from_millis(500),
            pt(0.1, 0.1),
        );
        control.hear(P, a, a);
        let b = run(
            &control,
            &s,
            a,
            a + Duration::from_millis(500),
            pt(0.8, 0.8),
        );
        control.hear(P, b, b);
        let frame = control
            .tick(
                PointTick {
                    world: world(&s),
                    selection: None,
                    pointer_override: Some(pt(0.8, 0.8)),
                    capturing: true,
                    now: b + Duration::from_millis(200),
                },
                |_| None,
            )
            .frame
            .unwrap();
        assert_eq!(frame.point, pt(0.8, 0.8));
        assert_eq!(frame.id, 2);
    }

    #[test]
    fn never_mind_clears_at_once_and_okay_does_not() {
        let control = PointControl::default();
        control.set(&on());
        let s = scene(SceneSourceKind::Screen);
        let start = Instant::now();
        let now = run(
            &control,
            &s,
            start,
            start + Duration::from_millis(500),
            pt(0.4, 0.4),
        );
        assert_eq!(control.hear(P, now, now), Heard::Marked);
        // "look at this, okay, notice how…": "okay" is no command at all.
        assert!(
            parse("look at this, okay, notice how")
                .iter()
                .all(|phrase| phrase.command == P)
        );
        assert!(control.marking(now + Duration::from_millis(100)));
        let later = now + Duration::from_millis(400);
        assert_eq!(control.hear(CLEAR, later, later), Heard::Cleared);
        assert!(!control.marking(later));
        // Nothing to clear.
        assert_eq!(control.hear(CLEAR, later, later), Heard::Ignored);
    }

    #[test]
    fn hide_screen_removes_the_mark_in_the_same_tick() {
        let control = PointControl::default();
        control.set(&on());
        let s = scene(SceneSourceKind::Screen);
        let start = Instant::now();
        let now = run(
            &control,
            &s,
            start,
            start + Duration::from_millis(300),
            pt(0.4, 0.4),
        );
        control.hear(P, now, now);
        let showing = control.tick(
            PointTick {
                world: world(&s),
                selection: None,
                pointer_override: None,
                capturing: true,
                now: now + Duration::from_millis(8),
            },
            |_| None,
        );
        assert!(showing.frame.is_some() && showing.marking_changed);
        let hidden = control.tick(
            PointTick {
                world: PointWorld {
                    hidden: true,
                    ..world(&s)
                },
                selection: None,
                pointer_override: None,
                capturing: true,
                now: now + Duration::from_millis(16),
            },
            |_| panic!("the hidden screen is never sampled"),
        );
        assert_eq!(hidden.frame, None);
        assert!(hidden.marking_changed);
        assert_eq!(control.history_len(), 0);
        // Show: the mark does not come back.
        let shown = control.tick(
            PointTick {
                world: world(&s),
                selection: None,
                pointer_override: None,
                capturing: true,
                now: now + Duration::from_millis(32),
            },
            |_| None,
        );
        assert_eq!(shown.frame, None);
        // A key pressed while hidden is dropped.
        control.press(None);
        control.tick(
            PointTick {
                world: PointWorld {
                    hidden: true,
                    ..world(&s)
                },
                selection: None,
                pointer_override: Some(pt(0.5, 0.5)),
                capturing: true,
                now: now + Duration::from_millis(48),
            },
            |_| None,
        );
        let after = control.tick(
            PointTick {
                world: world(&s),
                selection: None,
                pointer_override: Some(pt(0.5, 0.5)),
                capturing: true,
                now: now + Duration::from_millis(64),
            },
            |_| None,
        );
        assert_eq!(after.frame, None);
    }

    #[test]
    fn a_takeover_a_check_or_a_camera_only_scene_ends_the_mark() {
        let s = scene(SceneSourceKind::Screen);
        let camera = scene(SceneSourceKind::Camera);
        for blocked in [
            PointWorld {
                takeover: true,
                ..world(&s)
            },
            PointWorld {
                benchmark: true,
                ..world(&s)
            },
            world(&camera),
        ] {
            let control = PointControl::default();
            control.press(None);
            let result = control.tick(
                PointTick {
                    world: blocked,
                    selection: None,
                    pointer_override: Some(pt(0.5, 0.5)),
                    capturing: true,
                    now: Instant::now(),
                },
                |_| None,
            );
            assert_eq!(result.frame, None);
        }
    }

    #[test]
    fn the_mark_ends_by_itself_and_says_so() {
        let control = PointControl::default();
        let s = scene(SceneSourceKind::Screen);
        let now = Instant::now();
        control.press(None);
        let tick = |at: Instant| {
            control.tick(
                PointTick {
                    world: world(&s),
                    selection: None,
                    pointer_override: Some(pt(0.5, 0.5)),
                    capturing: true,
                    now: at,
                },
                |_| None,
            )
        };
        assert!(tick(now).marking_changed);
        assert!(!tick(now + Duration::from_secs(1)).marking_changed);
        // Neon review (#3311): a mark that takes this one's place says so
        // too, for the app's private line about a name that marked nothing.
        control.press(None);
        assert!(tick(now + Duration::from_millis(1_500)).marking_changed);
        assert!(!tick(now + Duration::from_millis(1_600)).marking_changed);
        let gone = tick(now + Duration::from_secs(6));
        assert_eq!(gone.frame, None);
        assert!(gone.marking_changed);
    }

    #[test]
    fn reduce_motion_and_hold_reach_the_mark() {
        let control = PointControl::default();
        control.set(&PointSetParams {
            reduce_motion: Some(true),
            hold_ms: Some(2_000),
            look: Some(PointLook::Highlight),
            ..PointSetParams::default()
        });
        let s = scene(SceneSourceKind::Screen);
        let now = Instant::now();
        control.press(None);
        let tick = |at: Instant| {
            control
                .tick(
                    PointTick {
                        world: world(&s),
                        selection: None,
                        pointer_override: Some(pt(0.5, 0.5)),
                        capturing: true,
                        now: at,
                    },
                    |_| None,
                )
                .frame
        };
        let first = tick(now).unwrap();
        assert_eq!(first.opacity, 1.0);
        assert_eq!(first.look, PointLook::Highlight);
        assert!(tick(now + Duration::from_millis(1_990)).is_some());
        assert!(tick(now + Duration::from_millis(2_000)).is_none());
    }

    #[test]
    fn status_names_why_the_key_cannot_mark() {
        let control = PointControl::default();
        let s = scene(SceneSourceKind::Screen);
        let camera = scene(SceneSourceKind::Camera);
        let now = Instant::now();
        let reason = |w| control.status(w, now).unavailable_reason;
        assert_eq!(reason(world(&camera)).as_deref(), Some(NO_SCREEN_REASON));
        assert_eq!(
            reason(PointWorld {
                hidden: true,
                ..world(&s)
            })
            .as_deref(),
            Some(HIDDEN_REASON)
        );
        assert_eq!(
            reason(PointWorld {
                takeover: true,
                ..world(&s)
            })
            .as_deref(),
            Some(TAKEOVER_REASON)
        );
        assert_eq!(
            reason(PointWorld {
                benchmark: true,
                ..world(&s)
            })
            .as_deref(),
            Some(BENCHMARK_REASON)
        );
        assert_eq!(
            reason(PointWorld {
                pointer: PointerPlatform::Unsupported,
                ..world(&s)
            })
            .as_deref(),
            Some(PLATFORM_REASON)
        );
        assert_eq!(
            reason(PointWorld {
                pointer: PointerPlatform::SharedWindow,
                ..world(&s)
            })
            .as_deref(),
            Some(SHARED_WINDOW_REASON)
        );
        let ready = control.status(world(&s), now);
        assert!(ready.available && !ready.enabled && !ready.marking);
        assert_eq!(ready.look, PointLook::Circle);
        assert_eq!(ready.hold_ms, 3_000);
    }

    /// Neon review (#3278): no 30 Hz pointer reads on an idle Preview. The
    /// history samples only while a recording, stream or Clips ring runs;
    /// the key still reads the pointer when pressed.
    #[test]
    fn the_history_samples_only_while_a_session_runs() {
        let control = PointControl::default();
        control.set(&on());
        let s = scene(SceneSourceKind::Screen);
        let sel = selection();
        let idle = control.tick(
            PointTick {
                world: world(&s),
                selection: Some(&sel),
                pointer_override: None,
                capturing: false,
                now: Instant::now(),
            },
            |_| panic!("no pointer read on an idle Preview"),
        );
        assert_eq!(idle.frame, None);
        assert_eq!(control.history_len(), 0);
        control.press(None);
        let pressed = control.tick(
            PointTick {
                world: world(&s),
                selection: Some(&sel),
                pointer_override: None,
                capturing: false,
                now: Instant::now(),
            },
            |_| Some(pt(0.3, 0.3)),
        );
        assert!(pressed.frame.is_some());
        assert_eq!(control.history_len(), 0, "the key keeps no history");
    }

    /// Neon review (#3279): signed out, `point.set` keeps no consent, so a
    /// client's re-sync never gives back what sign-out took.
    #[test]
    fn no_consent_is_kept_while_signed_out() {
        assert_eq!(consent_to_store(Some(true), true), Some(true));
        assert_eq!(consent_to_store(Some(false), true), Some(false));
        assert_eq!(consent_to_store(Some(true), false), Some(false));
        assert_eq!(consent_to_store(None, false), None);
        assert_eq!(consent_to_store(None, true), None);
    }

    /// Neon review (#3278): sign-out takes the signed-out account's consent,
    /// the history, the hearing and the mark; Point's own settings stay.
    #[test]
    fn sign_out_purges_consent_history_hearing_and_the_mark() {
        let control = PointControl::default();
        control.set(&PointSetParams {
            enabled: Some(true),
            consent: Some(true),
            ..PointSetParams::default()
        });
        control.set_hearing(PointHearing {
            on: true,
            reason_code: None,
            message: None,
        });
        let s = scene(SceneSourceKind::Screen);
        let start = Instant::now();
        let now = run(
            &control,
            &s,
            start,
            start + Duration::from_millis(300),
            pt(0.5, 0.5),
        );
        assert_eq!(control.hear(P, now, now), Heard::Marked);
        assert!(control.purge_for_sign_out());
        let settings = control.settings();
        assert!(!settings.consent);
        assert!(settings.enabled);
        assert_eq!(control.history_len(), 0);
        let status = control.status(world(&s), now);
        assert!(!status.hearing.on && !status.marking);
        // Nothing left to purge.
        assert!(!control.purge_for_sign_out());
    }

    /// What `settle` tells clients of `world`, if anything.
    fn settled(control: &PointControl, world: PointWorld<'_>) -> Option<Option<String>> {
        let mut told = None;
        control.settle(world, Instant::now(), |status| {
            assert_eq!(status.available, status.unavailable_reason.is_none());
            told = Some(status.unavailable_reason.clone());
        });
        told
    }

    #[test]
    fn a_new_reason_is_told_once_without_a_tick() {
        // Lab checks: the app asked with no screen in the scene, then a
        // window was shared while no run drew; and a scene that gains a
        // screen where the pointer can't be read swaps one line for another
        // (plan 274 S2).
        let control = PointControl::default();
        let screen = scene(SceneSourceKind::Window);
        let shared = PointWorld {
            pointer: PointerPlatform::SharedWindow,
            ..world(&screen)
        };
        let empty = PointWorld {
            scene: None,
            ..shared
        };
        assert_eq!(settled(&control, shared), None, "no client asked yet");
        let asked = control.status(empty, Instant::now());
        assert_eq!(asked.unavailable_reason.as_deref(), Some(NO_SCREEN_REASON));
        // Another client's answer is not everyone's.
        control.status(shared, Instant::now());
        let line = Some(Some(SHARED_WINDOW_REASON.to_string()));
        assert_eq!(settled(&control, shared), line);
        assert_eq!(settled(&control, shared), None, "told once");
        // It can show again: told too.
        assert_eq!(settled(&control, world(&screen)), Some(None));
        // What every client was told is not told again.
        control.tell(shared, Instant::now(), |_| {});
        assert_eq!(settled(&control, shared), None);
    }

    #[test]
    fn a_tick_from_before_a_hide_never_tells_its_old_reason() {
        // Neon review (#3337): a tick already under way holds the world of
        // a moment ago. It ends or places its mark, and leaves the reason.
        let control = PointControl::default();
        let screen = scene(SceneSourceKind::Screen);
        let before = world(&screen);
        let hidden = PointWorld {
            hidden: true,
            ..before
        };
        let now = Instant::now();
        control.status(before, now);
        assert_eq!(
            settled(&control, hidden),
            Some(Some(HIDDEN_REASON.to_string()))
        );
        control.press(None);
        let stale = control.tick(
            PointTick {
                world: before,
                selection: None,
                pointer_override: Some(pt(0.5, 0.5)),
                capturing: false,
                now,
            },
            |_| None,
        );
        assert!(stale.marking_changed);
        let mut told = None;
        control.tell_mark(before, now, |status| told = Some(status.clone()));
        let told = told.expect("the mark is told");
        assert!(told.marking);
        assert_eq!(told.unavailable_reason.as_deref(), Some(HIDDEN_REASON));
        assert_eq!(settled(&control, hidden), None, "still the last one told");
        assert_eq!(settled(&control, before), Some(None), "Show is told");
    }
}
