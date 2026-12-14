//! Spinner (`components/ui/spinner.tsx`): the registry's SpinnerIcon
//! (Phosphor's CircleNotch) turning once a second, linear, the way
//! Tailwind's `animate-spin` does. One spinner everywhere work is in flight.
//! It announces itself as a status ("Loading", or the label it is given);
//! one beside its own words (a busy button's label) is `hidden` and stays
//! silent. 16 px in the foreground unless told otherwise. Reduce Motion
//! stops the turn.
//!
//! The glyph turns on GPUI's sprite clock
//! ([`gpui::Svg::with_timed_transformation`]): the renderer rotates it
//! between presents of the last scene, so a step renders no view and lays
//! nothing out (plan 261 S1). [`SPIN_FPS`] caps the presents.

use std::time::Duration;

use gpui::{
    App, ElementId, IntoElement, Role, SharedString, TimedTransformation, Transformation, Window,
    div, prelude::*,
};

use crate::{
    icon::{IconName, icon},
    theme::{Appearance, hsla, motion, resolve},
    tokens::Color,
};

/// One turn.
pub const TURN: Duration = Duration::from_secs(1);
/// The turn's presents a second (see the module header). Each is a present
/// of the window's last scene, not a redraw.
pub const SPIN_FPS: f32 = 30.0;

#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    size: f32,
    color: Option<Color>,
    label: SharedString,
    hidden: bool,
    appearance: Option<Appearance>,
}

impl Spinner {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Spinner {
            id: id.into(),
            size: 16.0,
            color: None,
            label: "Loading".into(),
            hidden: false,
            appearance: None,
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// The colour of the words it sits with; the foreground by default.
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// What it announces instead of "Loading".
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    /// Silent: its own words, or a parent, already say what is loading.
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for Spinner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let glyph = icon(
            IconName::CircleNotch,
            self.size,
            hsla(self.color.unwrap_or(t.foreground)),
        );
        let glyph = if motion(cx) {
            glyph.with_timed_transformation(
                TimedTransformation::rotation(TURN, Transformation::default())
                    .with_max_fps(SPIN_FPS),
            )
        } else {
            glyph
        };
        let spinner = div().id(self.id).flex_none().child(glyph);
        if self.hidden {
            spinner
        } else {
            spinner.role(Role::Status).aria_label(self.label)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinner_uses_one_second_turn_with_bounded_sprite_presents() {
        const { assert!(SPIN_FPS > 0.0 && SPIN_FPS <= 60.0) };
        assert_eq!(TURN, Duration::from_secs(1));
        let timed =
            TimedTransformation::rotation(TURN, Transformation::default()).with_max_fps(SPIN_FPS);
        assert_eq!(
            timed,
            TimedTransformation::rotation(Duration::from_secs(1), Transformation::default())
                .with_max_fps(SPIN_FPS)
        );
    }
}
