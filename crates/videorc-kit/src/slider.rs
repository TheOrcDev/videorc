//! Slider (`components/ui/slider.tsx`): gpui-base's Slider for the
//! behaviour (pointer, arrows, Page Up and Down, Home and End, the AccessKit
//! slider role), Liquid Chrome for the look. The range is the chrome fill
//! and the thumb a chrome bead on its rim, inside the track at both ends
//! (`thumbAlignment="edge"`).
//!
//! The value lives in a `SliderState` entity the screen owns
//! (`cx.new(|_| SliderState::new().min(0.).max(100.).default_value(40.))`),
//! which emits `SliderEvent::Change` and `Release`.
//!
//! As a gain fader (audiocn's `Fader`), [`Slider::origin`] starts the range
//! at 0 dB instead of the left end, so at unity nothing is filled. A skin (the
//! Retro LCD's `LCD_FADER`) replaces the colours with [`Slider::track_color`],
//! [`Slider::range_color`] and [`Slider::thumb_color`]: flat fills, no chrome.

use gpui::{
    App, ElementId, Entity, FocusHandle, IntoElement, SharedString, Window, div, prelude::*, px,
    relative,
};
pub use gpui_base::slider::{SliderEvent, SliderState, SliderValue};

use crate::{
    chrome::{self, Direction, box_shadow},
    switch::knob,
    theme::{Appearance, faded_over, ground, hsla, is_forced, resolve, with_alpha},
    tokens::{Color, Shadow},
};

/// The thumb's diameter.
const THUMB: f32 = 16.0;

/// The key context around every slider. gpui-base's slider sets none, so a
/// page that leaves a key to whatever takes it (the Studio's soundboard
/// digits: Electron's `soundKeyBlocked` yields to `role="slider"`) can tell
/// that a slider has the focus from the focused path's contexts.
pub const SLIDER_CONTEXT: &str = "Slider";

/// A place on the track as a share of its width plus pixels. The layout
/// resolves it, so it is right in every frame at any width: worked out from
/// the width the last paint measured, it stayed where the old width put it
/// after the window got narrower, and at the left end in the first frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stop {
    share: f32,
    offset: f32,
}

impl Stop {
    /// The track's left end.
    const START: Stop = Stop {
        share: 0.0,
        offset: 0.0,
    };

    /// The thumb's left edge at a fraction of the travel. Edge alignment: the
    /// thumb travels the track less its own width, `fraction * (width - THUMB)`.
    fn thumb_left(fraction: f32) -> Stop {
        Stop {
            share: fraction,
            offset: -fraction * THUMB,
        }
    }

    /// The thumb's centre at that fraction, where the range ends.
    fn centre(fraction: f32) -> Stop {
        let left = Stop::thumb_left(fraction);
        Stop {
            offset: left.offset + THUMB / 2.0,
            ..left
        }
    }
}

#[derive(IntoElement)]
pub struct Slider {
    state: Entity<SliderState>,
    disabled: bool,
    ground: Option<Color>,
    /// Where the range starts, as a fraction of the travel (0 = left end).
    origin: f32,
    track: Option<Color>,
    range: Option<Color>,
    thumb: Option<(Color, Color)>,
    accessibility_label: Option<SharedString>,
    appearance: Option<Appearance>,
}

impl Slider {
    pub fn new(state: &Entity<SliderState>) -> Self {
        Slider {
            state: state.clone(),
            disabled: false,
            ground: None,
            origin: 0.0,
            track: None,
            range: None,
            thumb: None,
            accessibility_label: None,
            appearance: None,
        }
    }

    /// The range runs from here to the thumb, as a fraction of the travel:
    /// a gain fader's 0 dB (`FaderRange` from `originPosition`).
    pub fn origin(mut self, fraction: f32) -> Self {
        self.origin = fraction.clamp(0.0, 1.0);
        self
    }

    /// The track's colour instead of `bg-foreground/15`.
    pub fn track_color(mut self, color: Color) -> Self {
        self.track = Some(color);
        self
    }

    /// A flat range in this colour instead of the chrome fill.
    pub fn range_color(mut self, color: Color) -> Self {
        self.range = Some(color);
        self
    }

    /// A flat thumb in `fill` on a 1 px `ring` instead of the chrome bead.
    pub fn thumb_color(mut self, fill: Color, ring: Color) -> Self {
        self.thumb = Some((fill, ring));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The colour the slider sits on, for the disabled pre-blend.
    pub fn ground(mut self, ground: Color) -> Self {
        self.ground = Some(ground);
        self
    }

    /// The name a screen reader reads when no label names the slider.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let ground = ground(self.ground, t);
        let disabled = self.disabled;
        // The keys work while this handle has focus; one per slider state.
        let focus: FocusHandle = window
            .use_keyed_state(ElementId::View(self.state.entity_id()), cx, |_, cx| {
                // A tab stop, so Tab reaches the slider and the arrow keys
                // move it (gpui's default handle is not one).
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let fraction = self.state.read(cx).percentage().end.clamp(0.0, 1.0);
        // The range runs between the origin and the thumb's centre.
        let (range_from, range_to) = if self.origin > 0.0 {
            let from = Stop::centre(self.origin.min(fraction));
            (from, Stop::centre(self.origin.max(fraction)))
        } else {
            (Stop::START, Stop::centre(fraction))
        };
        let well = self.track.unwrap_or(with_alpha(t.foreground, 0.15));
        let fade = |color: Color| {
            if disabled {
                faded_over(color, ground, 0.5)
            } else {
                color
            }
        };

        let range_fill = div()
            .debug_selector(|| "slider-range".into())
            .absolute()
            .top_0()
            .left(relative(range_from.share))
            .ml(px(range_from.offset))
            .h_full()
            // To the end stop from the right edge, so both ends follow the
            // track.
            .right(relative(1.0 - range_to.share))
            .mr(px(-range_to.offset))
            .rounded_full();
        let range_fill = match self.range {
            Some(color) => range_fill.bg(hsla(fade(color))),
            // Under a contrast theme the metal is `ButtonFace`, which is the
            // track's `Window`: the range is `Highlight`, as Progress's fill.
            None if is_forced(t) => range_fill.bg(hsla(fade(t.primary))),
            None if disabled => range_fill.bg(hsla(fade(t.chrome_fill_flat))),
            None => range_fill
                .shadow(chrome::shadows(t.chrome_fill_shadow))
                .child(chrome::metal(
                    t.chrome_fill_stops,
                    [2.0, 2.0, 2.0, 2.0],
                    Direction::Down,
                )),
        };
        let thumb_left = Stop::thumb_left(fraction);
        // A press focuses the slider, as Radix's thumb does on pointer down,
        // so the arrow keys move it next; the focus ring stays keyboard-only.
        let press_focus = focus.clone();
        let thumb = gpui_base::SliderThumb::new(&self.state)
            .disabled(disabled)
            .when(!disabled, |thumb| {
                // Capture phase: the thumb's own bubble-phase press stops
                // propagation (gpui-base starts its drag there) before a
                // bubble listener here would run, so a press on the thumb
                // never focused (L6, Scene Margin on 638dbecea).
                thumb.capture_any_mouse_down(move |event, window, cx| {
                    if event.button == gpui::MouseButton::Left {
                        press_focus.focus(window, cx);
                    }
                })
            })
            .debug_selector(|| "slider-thumb".into())
            .absolute()
            .top(px(-6.0))
            .left(relative(thumb_left.share))
            .ml(px(thumb_left.offset))
            .size(px(THUMB))
            .rounded_full();
        let thumb = if let Some((fill, ring)) = self.thumb {
            thumb.bg(hsla(fade(fill))).shadow(vec![box_shadow(&Shadow {
                inset: false,
                x: 0.0,
                y: 0.0,
                blur: 0.0,
                spread: 1.0,
                color: fade(ring),
            })])
        } else if disabled {
            thumb.bg(hsla(faded_over(t.knob, ground, 0.5)))
        } else {
            // hover:ring-4 ring-ring/30 around the bead.
            thumb
                .hover(|style| {
                    style.shadow(vec![box_shadow(&Shadow {
                        inset: false,
                        x: 0.0,
                        y: 0.0,
                        blur: 0.0,
                        spread: 4.0,
                        color: with_alpha(t.ring, 0.3),
                    })])
                })
                .child(knob(
                    t.chrome_bead_stops,
                    t.chrome_bead_drop,
                    t.knob_ring,
                    THUMB,
                ))
        };

        let mut slider = gpui_base::Slider::new(&self.state)
            .horizontal()
            .disabled(disabled);
        if !disabled {
            slider = slider.track_focus(&focus);
        }
        if let Some(label) = self.accessibility_label {
            slider = slider.accessibility_label(label);
        }
        let slider = slider.flex().w_full().items_center().child(
            gpui_base::SliderTrack::new(&self.state)
                .disabled(disabled)
                .when(!disabled, |track| {
                    let focus = focus.clone();
                    track.capture_any_mouse_down(move |event, window, cx| {
                        if event.button == gpui::MouseButton::Left {
                            focus.focus(window, cx);
                        }
                    })
                })
                .flex()
                .items_center()
                .w_full()
                .h(px(THUMB))
                .child(
                    gpui_base::SliderIndicator::new(&self.state)
                        .relative()
                        .w_full()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(hsla(fade(well)))
                        .child(range_fill)
                        .child(thumb),
                ),
        );
        // A plain wrapper, laid out as the slider was, that names it in the
        // key-context stack ([`SLIDER_CONTEXT`]).
        div()
            .key_context(SLIDER_CONTEXT)
            .flex()
            .w_full()
            .items_center()
            .child(slider)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{Bounds, Context, Pixels, Render, TestAppContext, VisualTestContext, canvas, size};

    use super::*;

    /// One slider across the window.
    struct Page {
        state: Entity<SliderState>,
        origin: f32,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w_full()
                .child(Slider::new(&self.state).origin(self.origin))
        }
    }

    fn page(
        cx: &mut TestAppContext,
        value: f32,
        origin: f32,
        width: f32,
    ) -> &mut VisualTestContext {
        cx.update(gpui_base::init);
        let (_, window) = cx.add_window_view(|_, cx| Page {
            state: cx.new(|_| SliderState::new().min(0.).max(100.).default_value(value)),
            origin,
        });
        window.simulate_resize(size(px(width), px(100.0)));
        window.run_until_parked();
        window
    }

    fn drawn(window: &mut VisualTestContext) -> (Bounds<Pixels>, Bounds<Pixels>) {
        (
            window.debug_bounds("slider-thumb").expect("the thumb"),
            window.debug_bounds("slider-range").expect("the range"),
        )
    }

    fn near(got: Pixels, want: f32) {
        assert!(
            (f32::from(got) - want).abs() < 0.51,
            "{got:?} is not {want}"
        );
    }

    /// Sources, 24 Dec 2026: a narrower window kept each thumb where the old
    /// width put it, past the track's end, until something else redrew it.
    #[gpui::test]
    fn the_thumb_and_the_range_follow_the_tracks_width(cx: &mut TestAppContext) {
        let window = page(cx, 100.0, 0.0, 600.0);
        for width in [600.0, 300.0, 420.0] {
            window.simulate_resize(size(px(width), px(100.0)));
            // One frame only: nothing may need a second one.
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            let (thumb, range) = drawn(window);
            near(thumb.right(), width);
            near(thumb.size.width, THUMB);
            near(range.left(), 0.0);
            near(range.right(), width - THUMB / 2.0);
        }
    }

    #[gpui::test]
    fn a_half_way_value_sits_in_the_middle(cx: &mut TestAppContext) {
        let window = page(cx, 50.0, 0.0, 416.0);
        let (thumb, range) = drawn(window);
        near(thumb.left(), 200.0);
        near(range.right(), 208.0);
    }

    /// Below half way the range ends past its share of the track (its right
    /// margin is negative): at the bottom it reaches the thumb's centre.
    #[gpui::test]
    fn a_low_value_still_ends_the_range_under_the_thumb(cx: &mut TestAppContext) {
        for (value, thumb_left, range_right) in [(0.0, 0.0, 8.0), (25.0, 100.0, 108.0)] {
            let window = page(cx, value, 0.0, 416.0);
            let (thumb, range) = drawn(window);
            near(thumb.left(), thumb_left);
            near(range.left(), 0.0);
            near(range.right(), range_right);
        }
    }

    /// A slider with something after it that reads its width (the player's
    /// marker pins), each read written down.
    struct Followed {
        state: Entity<SliderState>,
        read: Rc<RefCell<Vec<Pixels>>>,
    }

    impl Render for Followed {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (state, read) = (self.state.clone(), self.read.clone());
            div().w_full().child(Slider::new(&self.state)).child(canvas(
                move |_, _, cx| read.borrow_mut().push(state.read(cx).bounds().size.width),
                |_, _, _, _| {},
            ))
        }
    }

    /// The width is there from the first frame's prepaint, not a frame late.
    #[gpui::test]
    fn what_follows_a_slider_reads_its_width_in_the_same_frame(cx: &mut TestAppContext) {
        cx.update(gpui_base::init);
        let read = Rc::new(RefCell::new(Vec::new()));
        let seen = read.clone();
        let (_, window) = cx.add_window_view(|_, cx| Followed {
            state: cx.new(|_| SliderState::new()),
            read,
        });
        window.run_until_parked();
        let first = *seen.borrow().first().expect("the first frame");
        assert!(first > px(0.0), "{first:?}");
    }

    /// A gain fader: the range runs between 0 dB and the thumb, whichever
    /// side the thumb is on, and nothing is filled at 0 dB.
    #[gpui::test]
    fn a_faders_range_runs_from_its_origin(cx: &mut TestAppContext) {
        for (value, left, right) in [
            (75.0, 208.0, 308.0),
            (25.0, 108.0, 208.0),
            (50.0, 208.0, 208.0),
        ] {
            let window = page(cx, value, 0.5, 416.0);
            let (_, range) = drawn(window);
            near(range.left(), left);
            near(range.right(), right);
        }
    }
}
