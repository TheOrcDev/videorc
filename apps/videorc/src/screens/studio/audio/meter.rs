//! The Studio Audio section's segmented level meter (`level-meter.tsx`):
//! 24 segments on −60…0 dB, amber from −20, red from −9, with a held peak.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    AnyWindowHandle, App, Hsla, IntoElement, Role, SharedString, canvas, div, prelude::*, px,
};
use videorc_app_core::studio::audio_mixer::{METER_SEGMENTS, MeterView, segment_zone};
use videorc_kit::label::static_text;
use videorc_kit::theme::{TypeScale, hsla, with_alpha};
use videorc_kit::tokens::{Theme, text};

const SEGMENTS: usize = METER_SEGMENTS as usize;

/// A page's meter as its window last drew it. A level changes the meter about
/// ten times a second while somebody speaks, and a draw is always the whole
/// window: [`Self::show`] fills the segments of the picture that is already
/// there (W199, `patches/gpui-pre.patch` part 11).
pub struct DrawnMeter {
    /// What its segments are painted under.
    key: u64,
    drawn: Rc<Cell<Option<Drawn>>>,
}

#[derive(Clone, Copy)]
struct Drawn {
    window: AnyWindowHandle,
    inks: Inks,
}

impl Default for DrawnMeter {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            key: NEXT.fetch_add(1, Ordering::Relaxed),
            drawn: Rc::default(),
        }
    }
}

impl DrawnMeter {
    /// The page draws itself anew, with this meter or without it. Call it
    /// first in the page's `render`.
    pub fn forget(&self) {
        self.drawn.set(None);
    }

    /// Shows `meter` where the page last drew this one, without drawing the
    /// window. The caller keeps `meter` for the next draw. False: the page has
    /// to be drawn for it, so notify. That is so while assistive technology
    /// reads the window, as only a draw tells it the new level.
    ///
    /// Never call it while a window is drawn (`render`, paint, a focus
    /// listener): a notify is lost there, and the meter would stand still.
    pub fn show(&self, meter: MeterView, cx: &mut App) -> bool {
        // Not on the page: nothing there to change.
        let Some(Drawn { window, inks }) = self.drawn.get() else {
            return true;
        };
        let shown = window
            .update(cx, |_, window, _| {
                !window.is_a11y_active() && window.recolor_painted(self.key, &inks.fills(meter))
            })
            .unwrap_or(false);
        // The draw this asks for paints it again. None comes while another
        // page shows, and then there is nothing to ask for a second time.
        if !shown {
            self.forget();
        }
        shown
    }
}

/// The colours of a meter's segments, each zone's in full and at rest.
#[derive(Clone, Copy)]
struct Inks {
    ok: [Hsla; 2],
    warn: [Hsla; 2],
    clip: [Hsla; 2],
    hold: Hsla,
}

impl Inks {
    fn of(theme: &Theme) -> Self {
        let zone = |color| [hsla(color), hsla(with_alpha(color, 0.2))];
        Self {
            ok: zone(theme.meter_ok),
            warn: zone(theme.meter_warn),
            clip: zone(theme.meter_clip),
            hold: hsla(with_alpha(theme.foreground, 0.8)),
        }
    }

    fn fills(&self, meter: MeterView) -> [Hsla; SEGMENTS] {
        std::array::from_fn(|index| {
            let index = index as u8;
            let [full, rest] = match segment_zone(index) {
                "clip" => self.clip,
                "warn" => self.warn,
                _ => self.ok,
            };
            if index < meter.lit {
                full
            } else if meter.hold > 0 && index + 1 == meter.hold {
                self.hold
            } else {
                rest
            }
        })
    }
}

/// One Mixer-scale meter from [`MeterView`] (`LevelMeter variant="segmented"`):
/// a `bg-muted` 8 px track with full rounding; every segment shows its zone
/// (`--meter-ok`, `--meter-warn`, `--meter-clip`) at 20 % at rest and in
/// full where the level reaches, with 2 px between segments.
pub fn segmented_meter(
    drawn: &DrawnMeter,
    label: &'static str,
    meter: MeterView,
    muted: bool,
    theme: &Theme,
) -> impl IntoElement {
    let inks = Inks::of(theme);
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
    let key = drawn.key;
    for fill in inks.fills(meter) {
        let drawn = drawn.drawn.clone();
        let segment = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let window_handle = window.window_handle();
                drawn.set(Some(Drawn {
                    window: window_handle,
                    inks,
                }));
                window.paint_recolorable_quad(key, bounds, fill);
            },
        );
        row = row.child(segment.flex_1().h_full());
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

/// For the tests of the pages that show a meter.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use gpui::{Context, Entity, Render, TestAppContext, VisualTestContext, Window};

    /// A page in a window of its own that counts how often it is drawn.
    pub struct Counted<V: Render>(Entity<V>, usize);

    impl<V: Render> Render for Counted<V> {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.1 += 1;
            div().size_full().child(self.0.clone())
        }
    }

    /// Shows `page`; answers its window and the count so far.
    pub fn shown<V: Render>(
        page: Entity<V>,
        cx: &mut TestAppContext,
    ) -> (Entity<Counted<V>>, &mut VisualTestContext) {
        let (counted, window) = cx.add_window_view(|_, _| Counted(page, 0));
        window.run_until_parked();
        (counted, window)
    }

    pub fn draws<V: Render>(counted: &Entity<Counted<V>>, cx: &VisualTestContext) -> usize {
        counted.read_with(cx, |counted, _| counted.1)
    }

    impl DrawnMeter {
        /// The colours of the segments in the window's picture.
        pub fn picture(&self, window: &Window) -> Vec<Hsla> {
            window.recolorable_colors(self.key)
        }

        /// What the picture has to be for `meter`, at half the strength on a
        /// `muted` one.
        pub fn expected(&self, meter: MeterView, muted: bool) -> Vec<Hsla> {
            let fills = self.drawn.get().expect("drawn").inks.fills(meter);
            let opacity = if muted { 0.5 } else { 1. };
            fills.map(|fill| fill.opacity(opacity)).into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        Bounds, ContentMask, Context, Quad, Render, ScaledPixels, Scene, TestAppContext, Underline,
        Window, point, size,
    };
    use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};
    use videorc_kit::tokens::{DARK, LIGHT};

    /// Our GPUI's part of this (`patches/gpui-pre.patch` part 11), tested here
    /// because the crate's own tests can't be built outside its repository.
    #[test]
    fn a_scene_recolors_the_quads_of_a_key_and_no_other() {
        let quad = |x: f32, side: f32| {
            let bounds = Bounds {
                origin: point(ScaledPixels(x), ScaledPixels(0.)),
                size: size(ScaledPixels(side), ScaledPixels(side)),
            };
            Quad {
                bounds,
                content_mask: ContentMask {
                    bounds: Bounds {
                        origin: point(ScaledPixels(0.), ScaledPixels(0.)),
                        size: size(ScaledPixels(1000.), ScaledPixels(1000.)),
                    },
                },
                ..Default::default()
            }
        };
        let ink = |hue: f32| Hsla {
            h: hue,
            s: 1.,
            l: 0.5,
            a: 1.,
        };
        // Where each quad stands across, and what it shows.
        let picture = |scene: &Scene| {
            let mut quads: Vec<(f32, Hsla)> = scene
                .quads
                .iter()
                .map(|quad| (quad.bounds.origin.x.0, quad.background.as_solid().unwrap()))
                .collect();
            quads.sort_by(|a, b| a.0.total_cmp(&b.0));
            quads
        };
        let mut scene = Scene::default();
        let plain = |x, side, hue: f32| Quad {
            background: ink(hue).into(),
            ..quad(x, side)
        };
        // Quads may share an order with each other, but not with a line under
        // them.
        scene.insert_primitive(Underline {
            order: 0,
            pad: 0,
            bounds: quad(0., 100.).bounds,
            content_mask: quad(0., 100.).content_mask,
            color: ink(0.),
            thickness: ScaledPixels(1.),
            wavy: false.into(),
        });
        scene.insert_primitive(plain(0., 100., 0.1));
        scene.insert_recolorable_quad(7, quad(10., 10.), ink(0.2), 1.);
        scene.insert_recolorable_quad(8, quad(20., 10.), ink(0.3), 1.);
        scene.insert_recolorable_quad(7, quad(30., 10.), ink(0.4), 0.5);
        // Clipped away: it counts, and there is nothing of it to change.
        scene.insert_recolorable_quad(7, quad(2000., 10.), ink(0.4), 1.);
        // Painted last and over nothing, so it is sorted before those quads.
        scene.insert_primitive(plain(500., 10., 0.5));
        let order: Vec<f32> = scene
            .quads
            .iter()
            .map(|quad| quad.bounds.origin.x.0)
            .collect();
        scene.finish();
        let sorted: Vec<f32> = scene
            .quads
            .iter()
            .map(|quad| quad.bounds.origin.x.0)
            .collect();
        assert_ne!(order, sorted, "the test needs a sort that moves them");

        let painted = [
            (0., ink(0.1)),
            (10., ink(0.2)),
            (20., ink(0.3)),
            (30., ink(0.4).opacity(0.5)),
            (500., ink(0.5)),
        ];
        assert_eq!(picture(&scene), painted);
        for refused in [
            scene.recolor(9, &[ink(0.9)]),
            scene.recolor(7, &[ink(0.9); 2]),
            scene.recolor(7, &[]),
        ] {
            assert_eq!(refused, None);
        }
        assert_eq!(picture(&scene), painted, "a refusal changes nothing");

        let colors = [ink(0.6), ink(0.7), ink(0.8)];
        assert_eq!(scene.recolor(7, &colors), Some(true));
        assert_eq!(
            scene.recolor(7, &colors),
            Some(false),
            "it shows them already"
        );
        let mut recolored = painted;
        recolored[1].1 = ink(0.6);
        recolored[3].1 = ink(0.7).opacity(0.5);
        assert_eq!(picture(&scene), recolored);

        // A cached view's replay shows what the window shows now. The quad
        // that was clipped away isn't in it, so the next change is a draw.
        let mut next = Scene::default();
        next.replay(0..scene.len(), &scene);
        next.finish();
        assert_eq!(picture(&next), recolored);
        assert_eq!(next.recolor(7, &colors), None);
        assert_eq!(next.recolor(8, &[ink(0.9)]), Some(true));
        recolored[2].1 = ink(0.9);
        assert_eq!(picture(&next), recolored);

        scene.clear();
        assert_eq!(scene.recolor(7, &colors), None);
    }

    struct Page {
        theme: &'static Theme,
        muted: bool,
        meter: MeterView,
        drawn: DrawnMeter,
        with_meter: bool,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.drawn.forget();
            let meter =
                || segmented_meter(&self.drawn, "Level", self.meter, self.muted, self.theme);
            div().w(px(300.)).children(self.with_meter.then(meter))
        }
    }

    #[gpui::test]
    fn a_new_level_looks_as_a_draw_of_it_does_without_one(cx: &mut TestAppContext) {
        let levels = [(0, 0), (8, 15), (8, 9), (24, 0), (0, 3), (15, 21), (0, 0)]
            .map(|(lit, hold)| MeterView { lit, hold });
        for (theme, muted) in [
            (&LIGHT, false),
            (&LIGHT, true),
            (&DARK, false),
            (&DARK, true),
        ] {
            let page = cx.new(|_| Page {
                theme,
                muted,
                meter: levels[0],
                drawn: DrawnMeter::default(),
                with_meter: true,
            });
            let (counted, window) = testing::shown(page.clone(), cx);
            let picture = |window: &mut gpui::VisualTestContext| {
                window.update(|window, cx| page.read(cx).drawn.picture(window))
            };
            for pair in levels.windows(2) {
                let before = testing::draws(&counted, window);
                assert!(page.update(window, |page, cx| {
                    page.meter = pair[1];
                    page.drawn.show(page.meter, cx)
                }));
                window.run_until_parked();
                assert_eq!(testing::draws(&counted, window), before, "it was drawn");
                let shown = picture(window);
                page.update(window, |_, cx| cx.notify());
                window.run_until_parked();
                assert_eq!(testing::draws(&counted, window), before + 1);
                assert_eq!(shown.len(), SEGMENTS);
                assert_eq!(shown, picture(window), "{pair:?} muted {muted}");
            }
        }
    }

    #[gpui::test]
    fn a_level_only_a_draw_can_show_says_so(cx: &mut TestAppContext) {
        let page = cx.new(|_| Page {
            theme: &DARK,
            muted: false,
            meter: MeterView::default(),
            drawn: DrawnMeter::default(),
            with_meter: true,
        });
        let loud = MeterView { lit: 20, hold: 22 };
        let show = |cx: &mut gpui::VisualTestContext| {
            page.update(cx, |page, cx| page.drawn.show(loud, cx))
        };
        let (_, window) = testing::shown(page.clone(), cx);

        // About to be drawn anyway.
        assert!(!page.update(window, |page, cx| {
            cx.notify();
            page.drawn.show(loud, cx)
        }));
        window.run_until_parked();
        assert!(show(window));

        // A screen reader learns the level from a draw only.
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        assert!(!show(window));
        assert!(show(window), "one draw is enough to ask for");
        page.update(window, |_, cx| cx.notify());
        window.run_until_parked();
        assert!(!show(window), "drawn, so there is a level to tell again");

        // Not on the page: nothing to draw.
        page.update(window, |page, cx| {
            page.with_meter = false;
            cx.notify();
        });
        window.run_until_parked();
        assert!(show(window));
    }

    struct Meters(&'static Theme);

    impl Render for Meters {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(segmented_meter(
                    &DrawnMeter::default(),
                    "System audio level",
                    MeterView { lit: 8, hold: 15 },
                    false,
                    self.0,
                ))
                .child(segmented_meter(
                    &DrawnMeter::default(),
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
