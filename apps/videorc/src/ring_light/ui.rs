//! The ring light's control (plan 263 R4): one panel entity in two places.
//!
//! - **Under the Preview** ([`Placement::Studio`]): the Ring light toggle
//!   (pressed on the chrome plate while on) and a caret, "Ring light
//!   settings", that opens the popover. It sits at the start of the stage's
//!   foot row in every Preview state.
//! - **In the status bar** ([`Placement::StatusBar`]): a `StatusBarAction`,
//!   "Ring light", only while the light is on, on every page; a click opens
//!   the same popover from there.
//!
//! The popover (320 px) opens below its trigger (the kit's default anchor),
//! so the Preview above stays in view while the sliders move. It holds the
//! on/off switch, the screen, Brightness, Width, Warmth (its word after the
//! label, never a coloured track), the edges, auto-on, and the honest lines.

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Window, div, prelude::*, px,
};
use videorc_app_core::ring_light::color::{MAX_KELVIN, MIN_KELVIN};
use videorc_app_core::ring_light::displays::camera_screen;
use videorc_app_core::ring_light::settings::{
    MAX_BRIGHTNESS, MAX_WIDTH, MIN_BRIGHTNESS, MIN_WIDTH,
};
use videorc_app_core::ring_light::{
    DisplayId, Edge, RingLightSettings, RingLightState, Target, warmth_word,
};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::popover::Popover;
use videorc_kit::select::Select;
use videorc_kit::slider::{Slider, SliderEvent, SliderState, SliderValue};
use videorc_kit::status_bar_action::StatusBarAction;
use videorc_kit::switch::Switch;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::toggle_group::{ToggleGroup, ToggleItem};
use videorc_kit::tokens::text;

use super::{RingLightController, SHOWS_IN_CAPTURE};

pub const LABEL: &str = "Ring light";
pub const SETTINGS_LABEL: &str = "Ring light settings";
pub const SCREEN_LABEL: &str = "Screen";
pub const BRIGHTNESS_LABEL: &str = "Brightness";
pub const WIDTH_LABEL: &str = "Width";
pub const WARMTH_LABEL: &str = "Warmth";
pub const EDGES_LABEL: &str = "Edges";
pub const AUTO_ON_LABEL: &str = "Turn on when I record or go live";
pub const CAMERA_SCREEN_LINE: &str = "Your camera is on this screen.";
pub const MORE_LIGHT_LINE: &str = "For more light, turn up your screen's brightness.";
/// Under Brightness on a screen with extended range (EDR): the top of the
/// slider lights past its standard white (`Look::intensity`).
pub const BOOST_LINE: &str = "The top of the slider uses your screen's full brightness.";

/// The line under Brightness for a screen that can light `headroom` times
/// its standard white.
pub fn brightness_line(headroom: Option<f64>) -> &'static str {
    if headroom.is_some_and(|headroom| headroom > 1.0) {
        BOOST_LINE
    } else {
        MORE_LIGHT_LINE
    }
}

/// "Studio Display was disconnected. The ring light comes back when you
/// connect it."
pub fn disconnected_line(name: Option<&str>) -> String {
    let name = name.filter(|name| !name.trim().is_empty());
    format!(
        "{} was disconnected. The ring light comes back when you connect it.",
        name.unwrap_or("Your screen")
    )
}

/// The toggle's tooltip: the screen it lights ("On Studio Display").
pub fn tooltip_words(on: bool, screen: Option<&str>) -> String {
    match (on, screen) {
        (true, Some(screen)) => format!("On {screen}"),
        (true, None) => "On".to_string(),
        (false, _) => format!("Turn on the {}", LABEL.to_lowercase()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Studio,
    StatusBar,
}

/// One slider and the setting it writes.
struct Sliders {
    brightness: Entity<SliderState>,
    width: Entity<SliderState>,
    warmth: Entity<SliderState>,
    _subscriptions: Vec<Subscription>,
}

pub struct RingLightPanel {
    controller: Entity<RingLightController>,
    placement: Placement,
    open: bool,
    sliders: Option<Sliders>,
    /// Audit U5: the Studio's control says "Ring light" beside its bulb
    /// while the row has room (the Studio page says when).
    words: bool,
    _observe: Subscription,
}

fn single(value: &SliderValue) -> f32 {
    match value {
        SliderValue::Single(value) => *value,
        SliderValue::Range(_, end) => *end,
    }
}

impl RingLightPanel {
    pub fn new(
        controller: Entity<RingLightController>,
        placement: Placement,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&controller, |this, controller, cx| {
            // ⌘K's "Ring light settings" asks the Studio's control to open.
            if this.placement == Placement::Studio
                && controller.update(cx, |controller, _| controller.take_settings_request())
            {
                this.set_open(true, cx);
            }
            cx.notify();
        });
        Self {
            controller,
            placement,
            open: false,
            sliders: None,
            words: true,
            _observe: observe,
        }
    }

    /// Audit U5: whether the Studio's control has room for its words.
    pub fn set_words_shown(&mut self, words: bool, cx: &mut Context<Self>) {
        if self.words != words {
            self.words = words;
            cx.notify();
        }
    }

    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.sliders = Some(self.make_sliders(cx));
        }
        cx.notify();
    }

    /// Sliders at the settings' values each time the popover opens.
    fn make_sliders(&self, cx: &mut Context<Self>) -> Sliders {
        let settings = self.controller.read(cx).settings().clone();
        let brightness = cx.new(|_| {
            SliderState::new()
                .min(MIN_BRIGHTNESS * 100.)
                .max(MAX_BRIGHTNESS * 100.)
                .step(1.)
                .default_value(settings.brightness * 100.)
        });
        let width = cx.new(|_| {
            SliderState::new()
                .min(MIN_WIDTH * 100.)
                .max(MAX_WIDTH * 100.)
                .step(0.5)
                .default_value(settings.width * 100.)
        });
        let warmth = cx.new(|_| {
            SliderState::new()
                .min(MIN_KELVIN as f32)
                .max(MAX_KELVIN as f32)
                .step(100.)
                .default_value(settings.warmth_kelvin as f32)
        });
        let subscriptions = vec![
            follow(
                &brightness,
                &self.controller,
                |settings, value| settings.brightness = value / 100.,
                cx,
            ),
            follow(
                &width,
                &self.controller,
                |settings, value| settings.width = value / 100.,
                cx,
            ),
            follow(
                &warmth,
                &self.controller,
                |settings, value| settings.warmth_kelvin = value.round() as u32,
                cx,
            ),
        ];
        Sliders {
            brightness,
            width,
            warmth,
            _subscriptions: subscriptions,
        }
    }

    fn popover(&self, id: &'static str, trigger: Trigger, cx: &mut Context<Self>) -> Popover {
        let entity = cx.entity().downgrade();
        let content = cx.entity().downgrade();
        let popover = Popover::new(id)
            .open(self.open)
            .width(320.)
            .on_open_change(move |open, _, cx| {
                let _ = entity.update(cx, |panel, cx| panel.set_open(open, cx));
            })
            .content(move |window, cx| {
                content
                    .update(cx, |panel, cx| panel.content(window, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            });
        match trigger {
            Trigger::Caret(button) => popover.trigger(button),
            Trigger::Chip(chip) => popover.trigger_with(move |_, _, _| chip),
        }
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let controller = self.controller.read(cx);
        let state = controller.state().clone();
        let settings = controller.settings().clone();
        let core = controller.core();
        let screens = core.screens();
        let unavailable = match &state {
            RingLightState::Unavailable { reason } => Some(reason.clone()),
            _ => None,
        };
        let disabled = unavailable.is_some();
        let lost_name = matches!(state, RingLightState::Lost { .. })
            .then(|| core.lost_display_name())
            .map(|name| disconnected_line(name.as_deref()));
        let picked: Option<DisplayId> = settings.display.clone().or(match core.target() {
            Target::Screen(id) => Some(id),
            _ => None,
        });
        let capture_note = core.capture_note();
        let brightness_words = brightness_line(picked.as_ref().and_then(|picked| {
            screens
                .iter()
                .find(|screen| &screen.id == picked)
                .map(|screen| screen.headroom)
        }));
        let camera_on_picked = picked
            .as_ref()
            .is_some_and(|picked| camera_screen(&screens, core.camera_builtin()) == Some(picked));
        let line = |id: &'static str, words: String| {
            div()
                .id(id)
                .type_scale(text::META)
                .text_color(muted)
                .child(words)
        };
        let label = |words: &'static str, value: Option<String>| {
            div()
                .flex()
                .justify_between()
                .type_scale(text::LABEL)
                .text_color(hsla(t.foreground))
                .child(words)
                .children(value.map(|value| div().text_color(muted).child(value)))
        };

        let toggle = self.controller.clone();
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .type_scale(text::SECTION)
                    .text_color(hsla(t.foreground))
                    .child(LABEL),
            )
            .child(
                Switch::new("ring-light-switch")
                    .accessibility_label(LABEL)
                    .checked(state.is_on())
                    .disabled(disabled)
                    .on_change(move |on, _, cx| {
                        toggle.update(cx, |controller, cx| controller.set_on(on, cx));
                    }),
            );

        let mut screen_select = Select::new("ring-light-screen")
            .accessibility_label(SCREEN_LABEL)
            .full_width(true)
            .disabled(disabled || screens.is_empty())
            .value(picked.as_ref().map(|id| SharedString::from(id.to_string())));
        for screen in &screens {
            screen_select = screen_select.option(screen.id.to_string(), screen.name.clone());
        }
        let pick = self.controller.clone();
        let screen_select = screen_select.on_change(move |value, _, cx| {
            pick.update(cx, |controller, cx| {
                controller.update_settings(
                    |settings| settings.display = Some(DisplayId::new(value)),
                    cx,
                )
            });
        });

        let edges_now: Vec<SharedString> = settings
            .edges
            .list()
            .into_iter()
            .map(|edge| SharedString::from(edge.id()))
            .collect();
        let mut edges = ToggleGroup::new("ring-light-edges")
            .multiple(true)
            .xs(true)
            .accessibility_label(EDGES_LABEL)
            .disabled(disabled)
            .value(edges_now);
        for edge in Edge::ALL {
            edges = edges.item(ToggleItem::new(edge.id(), edge.label()));
        }
        let edges_writer = self.controller.clone();
        let edges = edges.on_change(move |values, _, cx| {
            edges_writer.update(cx, |controller, cx| {
                controller.update_settings(
                    |settings| {
                        for edge in Edge::ALL {
                            let on = values.iter().any(|value| value.as_ref() == edge.id());
                            settings.edges = settings.edges.with(edge, on);
                        }
                    },
                    cx,
                )
            });
        });

        let auto = self.controller.clone();
        let auto_on = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.foreground))
                    .child(AUTO_ON_LABEL),
            )
            .child(
                Switch::new("ring-light-auto-on")
                    .accessibility_label(AUTO_ON_LABEL)
                    .checked(settings.auto_on_session)
                    .disabled(disabled)
                    .on_change(move |on, _, cx| {
                        auto.update(cx, |controller, cx| {
                            controller.update_settings(|settings| settings.auto_on_session = on, cx)
                        });
                    }),
            );

        let sliders = self.sliders.as_ref().map(|sliders| {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(label(BRIGHTNESS_LABEL, None))
                        .child(
                            Slider::new(&sliders.brightness)
                                .accessibility_label(BRIGHTNESS_LABEL)
                                .disabled(disabled),
                        )
                        .child(line("ring-light-more-light", brightness_words.to_string())),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(label(WIDTH_LABEL, None))
                        .child(
                            Slider::new(&sliders.width)
                                .accessibility_label(WIDTH_LABEL)
                                .disabled(disabled),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(label(
                            WARMTH_LABEL,
                            Some(warmth_word(settings.warmth_kelvin).to_string()),
                        ))
                        .child(
                            Slider::new(&sliders.warmth)
                                .accessibility_label(WARMTH_LABEL)
                                .disabled(disabled),
                        ),
                )
        });

        div()
            .id("ring-light-settings")
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(12.))
            .child(header)
            .children(unavailable.map(|reason| line("ring-light-unavailable", reason)))
            // Linux says it under Screen instead (`capture_note`), once.
            .children(
                (state.shows_in_capture() && capture_note.is_none())
                    .then(|| line("ring-light-shows", SHOWS_IN_CAPTURE.to_string())),
            )
            .children(lost_name.map(|words| line("ring-light-disconnected", words)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(label(SCREEN_LABEL, None))
                    .child(screen_select)
                    .children(
                        camera_on_picked
                            .then(|| line("ring-light-camera-screen", CAMERA_SCREEN_LINE.into())),
                    )
                    // Linux: the portal can't leave the light out (R6).
                    .children(
                        capture_note.map(|note| line("ring-light-capture-note", note.to_string())),
                    ),
            )
            .children(sliders)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(label(EDGES_LABEL, None))
                    .child(edges),
            )
            .child(auto_on)
            .into_any_element()
    }
}

/// A slider's moves written into the settings as it is dragged.
fn follow(
    state: &Entity<SliderState>,
    controller: &Entity<RingLightController>,
    write: fn(&mut RingLightSettings, f32),
    cx: &mut Context<RingLightPanel>,
) -> Subscription {
    let controller = controller.clone();
    cx.subscribe(state, move |_, _, event: &SliderEvent, cx| {
        let value = match event {
            SliderEvent::Change(value) | SliderEvent::Release(value) => single(value),
        };
        controller.update(cx, |controller, cx| {
            controller.update_settings(|settings| write(settings, value), cx);
        });
    })
}

enum Trigger {
    Caret(Button),
    Chip(StatusBarAction),
}

impl Render for RingLightPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let controller = self.controller.read(cx);
        let state = controller.state().clone();
        let on = state.is_on();
        let screen = controller.core().display_name();
        let reason = match &state {
            RingLightState::Unavailable { reason } => Some(reason.clone()),
            _ => None,
        };
        match self.placement {
            Placement::StatusBar => {
                if !on {
                    // Neon review 6: a chip turned off from inside its own
                    // popover unmounts without an open-change; forget it was
                    // open, so the next turn on doesn't pop it up.
                    self.open = false;
                    self.sliders = None;
                    return div().into_any_element();
                }
                let chip = StatusBarAction::new("ring-light-chip", LABEL)
                    .icon(icon(IconName::Lightbulb, 14., hsla(t.muted_foreground)))
                    .text(LABEL)
                    .pressed(self.open)
                    .tooltip(tooltip_words(true, screen.as_deref()), None)
                    // A click listener gives the node its press action, as
                    // the bell's (#2786); the popover opens on the press.
                    .on_click(|_, _, _| {});
                self.popover("ring-light-chip-popover", Trigger::Chip(chip), cx)
                    .into_any_element()
            }
            Placement::Studio => {
                let toggle = self.controller.clone();
                let bulb = icon(IconName::Lightbulb, 16., hsla(t.foreground));
                let mut item = if self.words {
                    // Audit U5: the bulb and its name, a chip with a
                    // leading mark.
                    ToggleItem::new("on", LABEL).chip(true).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(bulb)
                            .child(LABEL),
                    )
                } else {
                    ToggleItem::new("on", LABEL).child(bulb)
                }
                .disabled(reason.is_some());
                item = item.tooltip(
                    reason
                        .clone()
                        .unwrap_or_else(|| tooltip_words(on, screen.as_deref())),
                );
                let group = ToggleGroup::new("ring-light-toggle")
                    .accessibility_label(LABEL)
                    .disabled(reason.is_some())
                    .value(if on { vec!["on"] } else { Vec::new() })
                    .item(item)
                    .on_change(move |values, _, cx| {
                        let want = !values.is_empty();
                        toggle.update(cx, |controller, cx| controller.set_on(want, cx));
                    });
                let caret = Button::new("ring-light-settings-button")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::IconXs)
                    .icon(IconName::CaretDown)
                    .accessibility_label(SETTINGS_LABEL)
                    .tooltip(SETTINGS_LABEL);
                div()
                    .id("ring-light-control")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(group)
                    .child(self.popover("ring-light-settings-popover", Trigger::Caret(caret), cx))
                    .into_any_element()
            }
        }
    }
}

/// The two panels, made once with the controller.
pub struct Panels {
    pub studio: Entity<RingLightPanel>,
    pub status_bar: Entity<RingLightPanel>,
}

impl Panels {
    pub fn new(controller: &Entity<RingLightController>, cx: &mut App) -> Self {
        Self {
            studio: cx.new(|cx| RingLightPanel::new(controller.clone(), Placement::Studio, cx)),
            status_bar: cx
                .new(|cx| RingLightPanel::new(controller.clone(), Placement::StatusBar, cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_name_the_screen() {
        assert_eq!(
            disconnected_line(Some("Studio Display")),
            "Studio Display was disconnected. The ring light comes back when you connect it."
        );
        assert_eq!(
            disconnected_line(Some(" ")),
            "Your screen was disconnected. The ring light comes back when you connect it."
        );
        assert_eq!(
            tooltip_words(true, Some("Studio Display")),
            "On Studio Display"
        );
        assert_eq!(
            tooltip_words(false, Some("Studio Display")),
            "Turn on the ring light"
        );
    }

    #[test]
    fn the_brightness_line_says_what_the_top_of_the_slider_does() {
        assert_eq!(brightness_line(Some(5.0)), BOOST_LINE);
        assert_eq!(brightness_line(Some(1.0)), MORE_LIGHT_LINE);
        assert_eq!(brightness_line(None), MORE_LIGHT_LINE);
    }

    /// `docs/ui-copy.md`: sentence case, no em dash, a full stop on a line.
    #[test]
    fn the_copy_is_sentence_case_without_em_dashes() {
        for words in [
            LABEL,
            SETTINGS_LABEL,
            AUTO_ON_LABEL,
            CAMERA_SCREEN_LINE,
            MORE_LIGHT_LINE,
            BOOST_LINE,
            SHOWS_IN_CAPTURE,
        ] {
            assert!(!words.contains('\u{2014}'), "{words}");
            let mut chars = words.chars();
            assert!(chars.next().is_some_and(char::is_uppercase), "{words}");
        }
        for line in [
            CAMERA_SCREEN_LINE,
            MORE_LIGHT_LINE,
            BOOST_LINE,
            SHOWS_IN_CAPTURE,
        ] {
            assert!(line.ends_with('.'), "{line}");
        }
    }
}
