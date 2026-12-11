//! The Studio Audio section's segmented level meter (`level-meter.tsx`):
//! 24 segments on −60…0 dB, amber from −20, red from −9, with a held peak.

use gpui::{IntoElement, Role, SharedString, div, prelude::*, px};
use videorc_app_core::studio::audio_mixer::{METER_SEGMENTS, MeterView, segment_zone};
use videorc_kit::label::static_text;
use videorc_kit::theme::{TypeScale, hsla, with_alpha};
use videorc_kit::tokens::{Theme, text};

/// One Mixer-scale meter from [`MeterView`] (`LevelMeter variant="segmented"`):
/// a `bg-muted` 8 px track with full rounding; every segment shows its zone
/// (`--meter-ok`, `--meter-warn`, `--meter-clip`) at 20 % at rest and in
/// full where the level reaches, with 2 px between segments.
pub fn segmented_meter(
    label: &'static str,
    meter: MeterView,
    muted: bool,
    theme: &Theme,
) -> impl IntoElement {
    let zone = |index: u8| match segment_zone(index) {
        "clip" => theme.meter_clip,
        "warn" => theme.meter_warn,
        _ => theme.meter_ok,
    };
    let hold = hsla(with_alpha(theme.foreground, 0.8));
    let value = if muted {
        "Muted".to_string()
    } else {
        format!("{} of {METER_SEGMENTS} segments", meter.lit)
    };
    let mut row = div()
        .id(label)
        .role(Role::Meter)
        .aria_label(label)
        .aria_value(value)
        .aria_numeric_value(f64::from(meter.lit))
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(f64::from(METER_SEGMENTS))
        .w_full()
        .h(px(8.))
        .flex()
        .items_center()
        .gap(px(2.))
        .rounded_full()
        .overflow_hidden()
        .bg(hsla(theme.muted))
        .opacity(if muted { 0.5 } else { 1.0 });
    for index in 0..METER_SEGMENTS {
        let lit = index < meter.lit;
        let is_hold = meter.hold > 0 && index + 1 == meter.hold;
        let color = if is_hold && !lit {
            hold
        } else if lit {
            hsla(zone(index))
        } else {
            hsla(with_alpha(zone(index), 0.2))
        };
        row = row.child(div().flex_1().h_full().bg(color));
    }
    row
}

/// A quiet secondary line under a meter or picker, named by an id of its own:
/// two lines with the same words under one parent (a status and a reason that
/// read alike) would otherwise be one a11y node twice.
pub fn meta_line_with_id(
    theme: &Theme,
    id: &'static str,
    text_value: impl Into<SharedString>,
) -> impl IntoElement {
    div()
        .type_scale(text::META)
        .text_color(hsla(theme.muted_foreground))
        .child(videorc_kit::label::static_text_with_id(id, text_value))
}

/// A quiet secondary line under a meter or picker.
pub fn meta_line(theme: &Theme, text_value: impl Into<SharedString>) -> impl IntoElement {
    div()
        .type_scale(text::META)
        .text_color(hsla(theme.muted_foreground))
        .child(static_text(text_value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, Window};
    use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};
    use videorc_kit::tokens::{DARK, LIGHT};

    struct Meters(&'static Theme);

    impl Render for Meters {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(segmented_meter(
                    "System audio level",
                    MeterView { lit: 8, hold: 15 },
                    false,
                    self.0,
                ))
                .child(segmented_meter(
                    "Microphone level",
                    MeterView::default(),
                    true,
                    self.0,
                ))
                .child(meta_line(self.0, "Level unavailable"))
        }
    }

    #[gpui::test]
    fn meters_expose_their_channel_and_current_level(cx: &mut TestAppContext) {
        for theme in [&LIGHT, &DARK] {
            let (_, window) = cx.add_window_view(|_, _| Meters(theme));
            window.update(|window, _| window.activate_a11y_in_process());
            window.run_until_parked();
            let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
            let tree = parse_gpui_tree(&dump).unwrap();
            for (name, value) in [
                ("System audio level", "8 of 24 segments"),
                ("Microphone level", "Muted"),
            ] {
                let meter = UiSelector::label(name).find(&tree).unwrap();
                assert_eq!(meter.role, "meter");
                assert_eq!(meter.value.as_deref(), Some(value));
            }
            assert!(UiSelector::label("Level unavailable").find(&tree).is_some());
        }
    }
}
