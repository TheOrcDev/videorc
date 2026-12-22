//! Kbd: a key chip (`components/ui/kbd.tsx`), a glass keycap with a bright
//! top edge and a dark bottom edge and the secondary-grey glyph. A shortcut
//! goes through `ShortcutKeys`, which prints it per platform into this chip.

use gpui::{
    App, ColorSpace, ElementId, FontWeight, IntoElement, SharedString, Window, div,
    linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::{
    chrome::box_shadow,
    label::static_text,
    theme::{Appearance, FONT, hsla, is_forced, resolve, with_alpha},
    tokens::{Color, Shadow, radius},
};

#[derive(IntoElement)]
pub struct Kbd {
    label: SharedString,
    /// Scopes the chip's words in the accessibility tree. Its words are a
    /// `Label` node whose id is made from them (`text:⌘K`), so two chips with
    /// the same words under one id'd parent would be one node twice (a
    /// debug-build panic, a dropped node in release). Give each repeated
    /// chip an id of its own.
    id: Option<ElementId>,
    on_filled: Option<Color>,
    appearance: Option<Appearance>,
}

impl Kbd {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Kbd {
            label: label.into(),
            id: None,
            on_filled: None,
            appearance: None,
        }
    }

    /// Scopes the chip in the accessibility tree: two chips with the same
    /// words under one parent need ids of their own (the parent's id and
    /// the chip's index, say).
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Inside a filled button (the chrome primary, destructive, Record, Go
    /// Live) the grey keycap reads at 2.38:1, so the chip takes the
    /// button's own ink on a faint fill of it, with no glass. Under a
    /// contrast theme it has no fill: see [`filled_chip`].
    pub fn on_filled(mut self, ink: Color) -> Self {
        self.on_filled = Some(ink);
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for Kbd {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let chip = div()
            .h(px(20.0))
            .min_w(px(20.0))
            .px(px(4.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .rounded(px(radius::CHIP))
            .border_1()
            .font_family(FONT)
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .child(static_text(self.label));
        let chip = match self.on_filled {
            Some(ink) => {
                let (fill, rim) = filled_chip(ink, is_forced(t));
                chip.border_color(hsla(rim))
                    .when_some(fill, |chip, fill| chip.bg(hsla(fill)))
                    .text_color(hsla(ink))
            }
            None => chip
                .border_color(hsla(t.keycap_rim))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(hsla(t.keycap_fill_top), 0.0),
                    linear_color_stop(hsla(t.keycap_fill_bottom), 1.0),
                )
                .color_space(ColorSpace::Oklab))
                .shadow(vec![
                    box_shadow(&Shadow {
                        inset: true,
                        x: 0.0,
                        y: 1.0,
                        blur: 0.0,
                        spread: 0.0,
                        color: t.keycap_highlight,
                    }),
                    box_shadow(&Shadow {
                        inset: true,
                        x: 0.0,
                        y: -1.0,
                        blur: 0.0,
                        spread: 0.0,
                        color: t.keycap_base,
                    }),
                ])
                .text_color(hsla(t.muted_foreground)),
        };
        match self.id {
            Some(id) => chip.id(id).into_any_element(),
            None => chip.into_any_element(),
        }
    }
}

/// A chip inside a filled button: its fill, if any, and its rim, for the
/// button's `ink`. A faint fill of the ink and a fainter rim; under a
/// contrast theme (`forced`) no fill and a rim of the ink itself, as
/// Chromium's forced colours draw it. A user can edit a contrast theme's
/// colours, and a tenth of a grey `ButtonText` over a black `ButtonFace`
/// lifts the ground the ink reads on: #777777 drops from 4.69:1 to 4.37:1,
/// under WCAG's 4.5:1. The ink on the button's own ground reads as well as
/// the palette lets it.
fn filled_chip(ink: Color, forced: bool) -> (Option<Color>, Color) {
    if forced {
        (None, ink)
    } else {
        (Some(with_alpha(ink, 0.1)), with_alpha(ink, 0.3))
    }
}

/// Key chips side by side with the standard gap (two shortcuts, or ↑ ↓).
/// A chip without an id of its own is scoped by its place in the group, so
/// a group may repeat a key (⌘ and ⌘).
pub fn kbd_group(chips: impl IntoIterator<Item = Kbd>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .children(chips.into_iter().enumerate().map(|(index, chip)| {
            if chip.id.is_some() {
                chip
            } else {
                chip.id(("kbd", index))
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        theme::{SystemColors, contrast_ratio, faded_over, forced_theme},
        tokens::{DARK, LIGHT},
    };

    /// A user's edit of a contrast theme: one grey for `ButtonText` and
    /// `WindowText` on a black `ButtonFace` (the review on
    /// TheOrcDev/videorc#3103). The grey reads 4.69:1 on black.
    const GREY_BUTTONS: SystemColors = SystemColors {
        window: 0x000000ff,
        window_text: 0x777777ff,
        highlight: 0xffffffff,
        highlight_text: 0x000000ff,
        hotlight: 0x75e9fcff,
        button_face: 0x000000ff,
        button_text: 0x777777ff,
    };

    /// The ground the chip's ink reads on: its fill over the button's.
    fn chip_ground(fill: Option<Color>, button: Color) -> Color {
        fill.map_or(button, |fill| faded_over(fill, button, 1.0))
    }

    #[test]
    fn a_filled_chip_has_no_tint_under_a_contrast_theme() {
        let t = forced_theme(&GREY_BUTTONS);
        let (button, ink) = (t.chrome_fill_flat, t.chrome_fill_ink);
        assert!(contrast_ratio(button, ink) >= 4.5, "the palette reads");
        let (fill, rim) = filled_chip(ink, true);
        assert_eq!((fill, rim), (None, ink));
        let ground = chip_ground(fill, button);
        assert!(
            contrast_ratio(ground, ink) >= 4.5,
            "{ink:08x} on {ground:08x}"
        );
        // The tint the other appearances keep would lift the ground past it.
        let (tint, _) = filled_chip(ink, false);
        assert!(contrast_ratio(chip_ground(tint, button), ink) < 4.5);
    }

    #[test]
    fn a_filled_chip_keeps_its_tint_in_the_stock_appearances() {
        for t in [&DARK, &LIGHT] {
            let ink = t.chrome_fill_ink;
            assert_eq!(
                filled_chip(ink, false),
                (Some(with_alpha(ink, 0.1)), with_alpha(ink, 0.3))
            );
        }
    }
}
