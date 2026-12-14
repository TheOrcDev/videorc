//! StatusDot (`components/status-dot.tsx`): ambient status, the glass
//! status dot (6 px, its tone, a 2 px halo and a glow), optionally pulsing,
//! and a monochrome 12 px label. It replaces a loud header badge.
//!
//! One tone vocabulary with StatusBadge (`lib/status-word.ts`): `Good`
//! works, `Warn` is degraded, `Error` failed, `Live` is recording or on air,
//! `Neutral` is idle. The label is a word in sentence case, already mapped
//! from its state ("Needs permission"), never a machine value.
//!
//! The pulse is Tailwind's `animate-ping`: a ring of the tone grows to
//! twice the dot and fades out, once a second. Reduce Motion stills it.
//!
//! The ring is a sprite on GPUI's animation clock
//! ([`gpui::Svg::with_timed_transformation`]): the renderer moves and fades
//! it between presents, so a step renders no view and lays nothing out.
//! The element animation it replaces notified the view that drew it, the
//! window's root, so every step rebuilt the whole window: ~12 whole-window
//! redraws a second for as long as a recording or a stream ran, the app's
//! CPU from ~3 % to ~11 % of a core (plan 261; 60 steps a second cost ~20 %,
//! G9cbo 12-03). [`PING_FPS`] caps the presents.

use std::time::Duration;

use gpui::{
    App, Easing, ElementId, IntoElement, SharedString, TimedTransformation, Transformation, Window,
    div, prelude::*, px, relative, size, svg,
};

use crate::{
    badge::dot,
    label::static_text_with_id,
    theme::{Appearance, hsla, motion, resolve},
    tokens::{Color, Theme},
};

/// One ping.
pub const PING: Duration = Duration::from_secs(1);
/// The ping's presents a second (see the module header). Each is a present
/// of the window's last scene, not a redraw; 15 a second matches the shipped
/// pulse rate while keeping whole-window Metal presents low.
pub const PING_FPS: f32 = 15.0;
const DOT: f32 = 6.0;
/// The ring at its largest, twice the dot: the sprite's size.
const RING: f32 = DOT * 2.0;
/// The ring's mask, a full disc (a monochrome sprite takes its tone).
const RING_SVG: &[u8] =
    b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 12 12'><circle cx='6' cy='6' r='6'/></svg>";
/// The ring's opacity as it leaves the dot.
const RING_ALPHA: f32 = 0.6;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusTone {
    Good,
    Warn,
    Error,
    Live,
    #[default]
    Neutral,
}

impl StatusTone {
    /// The tone's colour and its glow (`tone-*`): neutral has no glow.
    pub fn colors(self, t: &Theme) -> (Color, f32) {
        match self {
            StatusTone::Good => (t.success, t.chip_dot_glow),
            StatusTone::Warn => (t.warning, t.chip_dot_glow),
            StatusTone::Error => (t.destructive, t.chip_dot_glow),
            StatusTone::Live => (t.live, t.chip_dot_glow),
            StatusTone::Neutral => (t.muted_foreground, 0.0),
        }
    }
}

/// A lower-case, hyphenated machine value: `connected`, `device-missing`.
pub fn is_raw_status_value(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_lowercase() || c == '-')
}

/// The last resort for a state no map names yet: `device-missing` reads
/// "Device missing". A map that names the state always wins.
pub fn status_word_from_value(value: &str) -> String {
    let spaced = value
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => spaced,
    }
}

/// Dot at 60% to twice the dot, gone (`ping`, eased out).
///
/// The reference curve (Tailwind's `animate-ping`, ease-out cubic) the
/// tests pin; the sprite uses GPUI's nearest easing, `EaseOutQuint`, since
/// the renderer offers no cubic one.
pub fn ping(delta: f32) -> (f32, f32) {
    let eased = 1.0 - (1.0 - delta.clamp(0.0, 1.0)).powi(3);
    (DOT * (1.0 + eased), 0.6 * (1.0 - eased))
}

#[derive(IntoElement)]
pub struct StatusDot {
    id: ElementId,
    tone: StatusTone,
    label: Option<SharedString>,
    pulse: bool,
    appearance: Option<Appearance>,
}

impl StatusDot {
    pub fn new(id: impl Into<ElementId>) -> Self {
        StatusDot {
            id: id.into(),
            tone: StatusTone::Neutral,
            label: None,
            pulse: false,
            appearance: None,
        }
    }

    pub fn tone(mut self, tone: StatusTone) -> Self {
        self.tone = tone;
        self
    }

    /// A word in sentence case, already mapped from its state.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        let label = label.into();
        if cfg!(debug_assertions) && is_raw_status_value(&label) {
            eprintln!(
                "StatusDot got the raw status value \"{label}\". Map it to a status word first."
            );
        }
        self.label = Some(label);
        self
    }

    /// Rings out from the dot while something runs.
    pub fn pulse(mut self, pulse: bool) -> Self {
        self.pulse = pulse;
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for StatusDot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let (tone, glow) = self.tone.colors(t);
        let mut mark = div()
            .relative()
            .flex_none()
            .size(px(DOT))
            .flex()
            .items_center()
            .justify_center();
        if self.pulse && motion(cx) {
            // From the dot's size at 60 % to twice it, gone; eased out, as
            // `ping` (which the renderer's quint easing follows closely).
            mark = mark.child(
                svg()
                    .data(RING_SVG)
                    .absolute()
                    .left(relative(0.5))
                    .top(relative(0.5))
                    .ml(px(-RING / 2.0))
                    .mt(px(-RING / 2.0))
                    .size(px(RING))
                    .text_color(hsla(tone).opacity(RING_ALPHA))
                    .with_timed_transformation(
                        TimedTransformation::new(PING)
                            .from(Transformation::scale(size(0.5, 0.5)))
                            .to(Transformation::scale(size(1.0, 1.0)).with_alpha(0.0))
                            .with_easing(Easing::EaseOutQuint)
                            .with_max_fps(PING_FPS),
                    ),
            );
        }
        mark = mark.child(dot(tone, glow));
        div()
            .id(self.id)
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.0))
            .line_height(px(16.0))
            .text_color(hsla(t.muted_foreground))
            .child(mark)
            .children(self.label.map(|label| {
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .child(static_text_with_id("label", label))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_values_are_caught_and_words_pass() {
        assert!(is_raw_status_value("device-missing"));
        assert!(is_raw_status_value("connected"));
        assert!(!is_raw_status_value("Needs permission"));
        assert!(!is_raw_status_value("Ready"));
        assert!(!is_raw_status_value(""));
    }

    #[test]
    fn a_value_reads_as_a_sentence_case_word() {
        assert_eq!(status_word_from_value("device-missing"), "Device missing");
        assert_eq!(status_word_from_value("on_air"), "On air");
        assert_eq!(status_word_from_value("--"), "");
    }
    use crate::tokens::DARK;

    #[test]
    fn the_ping_grows_to_twice_the_dot_and_fades_out() {
        assert_eq!(ping(0.0), (6.0, 0.6));
        let (size, opacity) = ping(1.0);
        assert!((size - 12.0).abs() < 1e-6 && opacity.abs() < 1e-6);
        let (mid, faded) = ping(0.5);
        assert!(mid > 6.0 && mid < 12.0 && faded > 0.0 && faded < 0.6);
    }

    #[test]
    fn neutral_has_no_glow_and_every_tone_its_colour() {
        assert_eq!(
            StatusTone::Neutral.colors(&DARK),
            (DARK.muted_foreground, 0.0)
        );
        assert_eq!(StatusTone::Live.colors(&DARK).0, DARK.live);
        assert_eq!(StatusTone::Error.colors(&DARK).0, DARK.destructive);
        assert_eq!(StatusTone::Good.colors(&DARK).0, DARK.success);
        assert_eq!(StatusTone::Warn.colors(&DARK).0, DARK.warning);
    }
}
