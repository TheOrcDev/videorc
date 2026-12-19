//! Switch (`components/ui/switch.tsx`): gpui-base's Switch for the
//! behaviour (pointer, Space, focus, the AccessKit role and checked state),
//! Liquid Chrome for the look. On, the track is the chrome fill and the knob
//! the inverse bead; off, the track is recessed and the knob a chrome bead.
//! `small` is a 16 px track, not a control height.

use std::rc::Rc;

use gpui::{App, ElementId, IntoElement, SharedString, Window, div, prelude::*, px};

use crate::{
    chrome::{self, Direction, box_shadow},
    theme::{Appearance, faded_over, ground, hsla, is_forced, resolve, with_alpha},
    tokens::{Color, Shadow, Stop, Theme},
};

type ChangeHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type TooltipBuilder = Rc<dyn Fn(&mut Window, &mut App) -> gpui::AnyView>;

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    checked: bool,
    disabled: bool,
    small: bool,
    ground: Option<Color>,
    accessibility_label: Option<SharedString>,
    tooltip: Option<TooltipBuilder>,
    on_change: Option<ChangeHandler>,
    appearance: Option<Appearance>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Switch {
            id: id.into(),
            checked: false,
            disabled: false,
            small: false,
            ground: None,
            accessibility_label: None,
            tooltip: None,
            on_change: None,
            appearance: None,
        }
    }

    /// The value to show; the app renders the value `on_change` reports.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The 24 × 16 px switch.
    pub fn small(mut self, small: bool) -> Self {
        self.small = small;
        self
    }

    /// The colour the switch sits on, for the disabled pre-blend.
    pub fn ground(mut self, ground: Color) -> Self {
        self.ground = Some(ground);
        self
    }

    /// The name a screen reader reads when no label names the switch.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Called with the next value when the switch is toggled.
    /// A tooltip in the float glass's tooltip tier.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(Rc::new(crate::tooltip::tooltip(text)));
        self
    }

    /// A tooltip with the key chip `action` is bound to in the live keymap
    /// (`ShortcutTooltip`: System audio's key lives here, not on its row).
    pub fn tooltip_with_action(
        mut self,
        text: impl Into<SharedString>,
        action: &dyn gpui::Action,
    ) -> Self {
        self.tooltip = Some(Rc::new(crate::tooltip::tooltip_with_action(text, action)));
        self
    }

    /// A tooltip with an Electron accelerator's chips ("CmdOrCtrl+Shift+A"),
    /// for a key the app registers outside the keymap.
    pub fn tooltip_with_accelerator(
        mut self,
        text: impl Into<SharedString>,
        accelerator: impl Into<SharedString>,
    ) -> Self {
        self.tooltip = Some(Rc::new(crate::tooltip::tooltip_with_accelerator(
            text,
            accelerator,
        )));
        self
    }

    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

/// A bead on its rim: `ring-1 ring-knob-ring` over the bead's own drop.
pub(crate) fn knob(stops: &'static [Stop], drop: Color, ring: Color, size: f32) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .shadow(vec![
            box_shadow(&Shadow {
                inset: false,
                x: 0.0,
                y: 1.0,
                blur: 2.0,
                spread: 0.0,
                color: drop,
            }),
            box_shadow(&Shadow {
                inset: false,
                x: 0.0,
                y: 0.0,
                blur: 0.0,
                spread: 1.0,
                color: ring,
            }),
        ])
        .child(chrome::bead(stops))
}

/// A disabled track's fill: its own tone (the chrome's flat face on, the
/// recessed input off) faded to half over the ground.
fn disabled_track(t: &Theme, on: bool, ground: Color) -> Color {
    let track = if on {
        t.chrome_fill_flat
    } else {
        with_alpha(t.input, 0.9)
    };
    faded_over(track, ground, 0.5)
}

/// A disabled track's rim: the hairline over the ground, never faded.
fn disabled_rim(t: &Theme, ground: Color) -> Color {
    faded_over(t.border, ground, 1.0)
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let ground = ground(self.ground, t);
        let (w, h, size) = if self.small {
            (24.0, 16.0, 12.0)
        } else {
            (32.0, 20.0, 16.0)
        };
        let on = self.checked;
        let mut switch = gpui_base::Switch::new(self.id)
            .checked(on)
            .disabled(self.disabled)
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .p(px(2.0))
            .flex()
            .items_center()
            .rounded_full();
        if let Some(label) = self.accessibility_label {
            switch = switch.accessibility_label(label);
        }
        if let Some(tooltip) = self.tooltip {
            switch = switch.tooltip(move |window, cx| tooltip(window, cx));
        }
        if let Some(on_change) = self.on_change {
            switch = switch.on_change(move |next, _, window, cx| on_change(next, window, cx));
        }
        // On, the knob slides to the far end: translate-x(100% - 4px).
        let offset = if on { size - 4.0 } else { 0.0 };
        if is_forced(t) {
            // A contrast theme's toggle, as Windows draws its own: on, a
            // Highlight track and a HighlightText knob; off, a ButtonText
            // outline and knob. The 1 px edge takes 1 px of the padding.
            let (track, edge, plate) = if on {
                (t.primary, t.primary, t.primary_foreground)
            } else {
                (t.background, t.secondary_foreground, t.secondary_foreground)
            };
            let tone = |color| {
                hsla(if self.disabled {
                    faded_over(color, ground, 0.5)
                } else {
                    color
                })
            };
            return switch
                .p(px(1.0))
                .border_1()
                .border_color(tone(edge))
                .bg(tone(track))
                .child(
                    div()
                        .ml(px(offset))
                        .size(px(size))
                        .rounded_full()
                        .bg(tone(plate)),
                );
        }
        if self.disabled {
            // Flat and pre-blended over the ground: only the track's fill and
            // the knob fade. The hairline rim stays at full strength, so a
            // disabled switch keeps its track and never reads as a lone dot.
            // The 1 px rim takes 1 px of the padding.
            return switch
                .p(px(1.0))
                .border_1()
                .border_color(hsla(disabled_rim(t, ground)))
                .bg(hsla(disabled_track(t, on, ground)))
                .child(
                    div()
                        .ml(px(offset))
                        .size(px(size))
                        .rounded_full()
                        .bg(hsla(faded_over(t.knob, ground, 0.5))),
                );
        }
        if on {
            switch
                .shadow(chrome::shadows(t.chrome_fill_shadow))
                .child(chrome::metal(
                    t.chrome_fill_stops,
                    [h / 2.0; 4],
                    Direction::Down,
                ))
                .child(div().relative().ml(px(offset)).child(knob(
                    t.chrome_bead_ink_stops,
                    t.chrome_bead_ink_drop,
                    t.knob_ring,
                    size,
                )))
        } else {
            switch.bg(hsla(with_alpha(t.input, 0.9))).child(knob(
                t.chrome_bead_stops,
                t.chrome_bead_drop,
                t.knob_ring,
                size,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::contrast_ratio;

    /// A disabled switch keeps its track (the UI audit's U1: disabled, the
    /// faded off track vanished and left a grey dot). Off and on, in every
    /// appearance, the rim is told from the ground at least as well as an
    /// enabled off track is, and better than the faded fill.
    #[test]
    fn a_disabled_track_keeps_its_rim() {
        for appearance in Appearance::ALL {
            let t = appearance.theme();
            let ground = t.glass_solid;
            let rim = contrast_ratio(disabled_rim(t, ground), ground);
            let enabled_off =
                contrast_ratio(faded_over(with_alpha(t.input, 0.9), ground, 1.0), ground);
            assert!(
                rim >= enabled_off,
                "{appearance:?}: rim {rim:.2} under an enabled track's {enabled_off:.2}"
            );
            let off = contrast_ratio(disabled_track(t, false, ground), ground);
            assert!(rim > off, "{appearance:?}: rim {rim:.2}, off fill {off:.2}");
            // On keeps its faded chrome face, told from the ground.
            let on = disabled_track(t, true, ground);
            assert!(
                contrast_ratio(on, ground) > off,
                "{appearance:?}: on reads as off"
            );
        }
    }
}
