//! Button (`components/ui/button.tsx`): gpui-base's Button for the
//! behaviour (pointer, Enter and Space, focus, the AccessKit role and
//! disabled state), Liquid Chrome for the look.
//!
//! - `Default`: polished chrome, the primary. `Record` and its stop button:
//!   metallic red, lit while a recording or livestream runs. `GoLive` and
//!   End livestream: polished copper. Each has no border, so its light and
//!   shade reach the edge; hover lifts it, pressed turns it concave.
//! - `Chromatic`: a face of the solid in a 2 px ring of liquid chrome that
//!   flows around it. It always moves: one per screen.
//! - `Solid`, `Secondary` (the chip glass), `Outline`, `Ghost`,
//!   `Destructive` and `Link`: flat.
//!
//! A disabled button is pre-blended over the ground it sits on (`ground`
//! when given, else the fill of the dialog, popover or menu drawing it, else
//! the window's solid; `theme::ground`): GPUI fades each layer on its own,
//! where Chromium fades the button as one group.

use std::{rc::Rc, time::Duration};

use gpui::{
    Action, AnyElement, App, ClickEvent, ColorSpace, ElementId, FocusHandle, FontWeight,
    IntoElement, ParentElement, SharedString, Window, canvas, div, linear_color_stop,
    linear_gradient, prelude::*, px,
};
use smallvec::SmallVec;

use crate::{
    chrome::{
        self, Direction, MASK_BLACK, MASK_WHITE, box_shadow, conic_mask, paint_corners,
        ring_sprite, sample,
    },
    icon::{IconName, icon},
    theme::{
        Appearance, faded_over, ground, hsla, is_dark, is_forced, motion, resolve, with_alpha,
    },
    tokens::{Color, Shadow, Stop, Theme, radius, size},
};

/// The group every button's layers answer to for hover and pressed.
const GROUP: &str = "videorc-kit-button";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    /// Polished chrome: the primary.
    #[default]
    Default,
    /// The regular button: a flat fill in the primary ink.
    Solid,
    /// The chip glass, with the secondary tone under it on hover.
    Secondary,
    Outline,
    Ghost,
    Destructive,
    Link,
    /// Record and its stop button only: metallic red.
    Record,
    /// Go Live and End livestream only: polished copper.
    GoLive,
    /// A ring of liquid chrome that flows: one per screen.
    Chromatic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonSize {
    /// The desktop control height, 28 px.
    #[default]
    Default,
    /// 24 px, for dense rows only.
    Xs,
    Lg,
    /// A square at the control height.
    Icon,
    /// A 24 px square.
    IconXs,
}

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: Option<SharedString>,
    variant: ButtonVariant,
    size: ButtonSize,
    /// Horizontal padding of 6 px at the control height (Electron account
    /// trigger `px-1.5`). Not a size: the twin Size enum stays the React cva.
    dense: bool,
    /// Leading icon in the button's ink (`data-icon="inline-start"`).
    leading_icon: Option<IconName>,
    /// Trailing icon in the button's ink (`data-icon="inline-end"`).
    trailing_icon: Option<IconName>,
    disabled: bool,
    lit: bool,
    selected: bool,
    ground: Option<Color>,
    accessibility_label: Option<SharedString>,
    accessibility_description: Option<SharedString>,
    tooltip: Option<SharedString>,
    /// With `tooltip`: the chip reads this action's binding from the keymap.
    tooltip_action: Option<Box<dyn Action>>,
    /// A caller-owned focus handle (first run's autofocus).
    track_focus: Option<FocusHandle>,
    /// The widest the button grows; past it the label ends in an ellipsis.
    max_width: Option<f32>,
    on_click: Option<ClickHandler>,
    children: SmallVec<[AnyElement; 2]>,
    appearance: Option<Appearance>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Button {
            id: id.into(),
            label: None,
            variant: ButtonVariant::Default,
            size: ButtonSize::Default,
            dense: false,
            leading_icon: None,
            trailing_icon: None,
            disabled: false,
            lit: false,
            selected: false,
            ground: None,
            accessibility_label: None,
            accessibility_description: None,
            tooltip: None,
            tooltip_action: None,
            track_focus: None,
            max_width: None,
            on_click: None,
            children: SmallVec::new(),
            appearance: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The widest the button grows (`max-w-*` with a `truncate` label): a
    /// longer label ends in an ellipsis, its icons keep their size, and in
    /// a row narrower still the button shrinks with it. A value the
    /// streamer chose (a Twitch category) can be any length. Without it the
    /// button is as wide as its words.
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// Pad 6 px horizontally while keeping the size's height (Electron's
    /// account-menu trigger: `h-7` + `px-1.5`). Default pad is 12 px.
    pub fn dense(mut self, dense: bool) -> Self {
        self.dense = dense;
        self
    }

    /// Leading icon in the button's ink, with Electron leading-icon padding
    /// (`pl-2.5` default / `pl-2` at Xs).
    pub fn icon(mut self, name: IconName) -> Self {
        self.leading_icon = Some(name);
        self
    }

    /// Trailing icon after the words (a menu trigger's chevron), with
    /// Electron's inline-end padding (`pr-2.5` default / `pr-2` at Xs /
    /// `pr-3` at Lg).
    pub fn icon_end(mut self, name: IconName) -> Self {
        self.trailing_icon = Some(name);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Record only: lit while a recording or livestream runs.
    pub fn lit(mut self, lit: bool) -> Self {
        self.lit = lit;
        self
    }

    /// The colour the button sits on, for the disabled pre-blend and the
    /// chromatic ring's corners. It always wins; without it, the floating
    /// surface's fill, else the window's solid (`theme::ground`).
    pub fn ground(mut self, ground: Color) -> Self {
        self.ground = Some(ground);
        self
    }

    /// The name a screen reader reads, for an icon-only button.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// What a screen reader reads after the name (`aria-describedby`): the
    /// tooltip's words, when they say more than the button's own.
    pub fn accessibility_description(mut self, description: impl Into<SharedString>) -> Self {
        self.accessibility_description = Some(description.into());
        self
    }

    /// A tooltip whose key chip reads `action`'s binding from the live keymap
    /// (Search ⌘K, the theme toggle's D), so the chip cannot drift from the
    /// binding.
    pub fn tooltip_with_action(
        mut self,
        text: impl Into<SharedString>,
        action: &dyn Action,
    ) -> Self {
        self.tooltip = Some(text.into());
        self.tooltip_action = Some(action.boxed_clone());
        self
    }

    /// Takes this focus handle instead of its own, so a page can focus the
    /// button (`autoFocus`) or ask whether it holds focus.
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.track_focus = Some(handle.clone());
        self
    }

    /// A tooltip in the float glass's tooltip tier.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

/// A button opens a popover or a menu: it shows as expanded while open
/// (`aria-expanded`), as the React variants do.
impl gpui_base::Selectable for Button {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// One metal: its stops, its flat colour, its ink, its hover lift and its
/// light and shade.
struct Metal {
    stops: &'static [Stop],
    flat: Color,
    ink: Color,
    lift: Color,
    shadow: &'static [Shadow],
}

fn metal_of(t: &Theme, variant: ButtonVariant, lit: bool) -> Option<Metal> {
    match variant {
        ButtonVariant::Default => Some(Metal {
            stops: t.chrome_fill_stops,
            flat: t.chrome_fill_flat,
            ink: t.chrome_fill_ink,
            lift: t.chrome_fill_lift,
            shadow: t.chrome_fill_shadow,
        }),
        ButtonVariant::Record => Some(Metal {
            stops: if lit {
                t.chrome_led_stops
            } else {
                t.chrome_led_off_stops
            },
            flat: if lit {
                t.chrome_led_flat
            } else {
                t.chrome_led_off_flat
            },
            ink: record_ink(t, lit),
            lift: t.chrome_led_lift,
            shadow: t.chrome_led_shadow,
        }),
        ButtonVariant::GoLive => Some(Metal {
            stops: t.chrome_copper_stops,
            flat: t.chrome_copper_flat,
            ink: t.chrome_copper_ink,
            lift: t.chrome_copper_lift,
            shadow: t.chrome_copper_shadow,
        }),
        _ => None,
    }
}

/// Record's ink, for its words and for a glyph or keycap a caller lays on it:
/// `live_foreground`, except lit under a contrast theme, where the plate is
/// `Highlight` and its ink `HighlightText` (`primary_foreground`), the pair
/// Windows keeps readable in any palette a user edits.
pub fn record_ink(t: &Theme, lit: bool) -> Color {
    if lit && is_forced(t) {
        t.primary_foreground
    } else {
        t.live_foreground
    }
}

/// The 1 px edge a disabled metal keeps: `0 0 0 1px var(--chrome-edge)`.
fn edge(color: Color) -> gpui::BoxShadow {
    box_shadow(&Shadow {
        inset: false,
        x: 0.0,
        y: 0.0,
        blur: 0.0,
        spread: 1.0,
        color,
    })
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let ground = ground(self.ground, t);
        let moving = motion(cx);
        let disabled = self.disabled;
        let fade = |color: Color| {
            if disabled {
                faded_over(color, ground, 0.5)
            } else {
                color
            }
        };
        // Electron Link+Xs ("Open Sources"): h-auto p-0 text-xs font-normal.
        let link_inline =
            self.variant == ButtonVariant::Link && matches!(self.size, ButtonSize::Xs);
        let (height, mut pad, gap, text_size, line_height) = if link_inline {
            (0.0, 0.0, 0.0, 12.0, 16.0)
        } else {
            match self.size {
                ButtonSize::Default => (size::CONTROL, 12.0, 6.0, 14.0, 20.0),
                ButtonSize::Xs => (24.0, 10.0, 4.0, 12.0, 16.0),
                ButtonSize::Lg => (32.0, 16.0, 6.0, 14.0, 20.0),
                ButtonSize::Icon => (size::CONTROL, 0.0, 0.0, 14.0, 20.0),
                ButtonSize::IconXs => (24.0, 0.0, 0.0, 12.0, 16.0),
            }
        };
        // Dense keeps height; only the horizontal pad shrinks (not icon squares).
        if self.dense && !matches!(self.size, ButtonSize::Icon | ButtonSize::IconXs) {
            pad = 6.0;
        }
        let square = matches!(self.size, ButtonSize::Icon | ButtonSize::IconXs);
        let has_leading = self.leading_icon.is_some() && !square && !link_inline;
        let has_trailing = self.trailing_icon.is_some() && !square && !link_inline;
        // Electron `has-data-[icon=inline-start]:pl-2.5` / xs `pl-2`.
        let pad_l = if has_leading {
            match self.size {
                ButtonSize::Xs => 8.0,
                _ => 10.0,
            }
        } else {
            pad
        };
        // Electron `has-data-[icon=inline-end]:pr-2.5` / xs `pr-2` / lg `pr-3`.
        let pad_r = if has_trailing {
            match self.size {
                ButtonSize::Xs => 8.0,
                ButtonSize::Lg => 12.0,
                _ => 10.0,
            }
        } else {
            pad
        };
        let r = radius::CHIP;
        let ink = match self.variant {
            ButtonVariant::Default | ButtonVariant::Record | ButtonVariant::GoLive => {
                metal_of(t, self.variant, self.lit)
                    .map(|m| m.ink)
                    .unwrap_or(t.foreground)
            }
            ButtonVariant::Solid => t.primary_foreground,
            ButtonVariant::Secondary => t.secondary_foreground,
            ButtonVariant::Destructive => t.destructive,
            ButtonVariant::Link => t.primary,
            ButtonVariant::Outline | ButtonVariant::Ghost | ButtonVariant::Chromatic => {
                t.foreground
            }
        };
        let ink = fade(ink);
        let icon_px = if matches!(self.size, ButtonSize::Xs | ButtonSize::IconXs) {
            12.0
        } else {
            16.0
        };

        let expanded = self.selected;
        let weight = if link_inline {
            FontWeight::NORMAL
        } else {
            FontWeight::MEDIUM
        };
        let focus_id = ElementId::from((self.id.clone(), "focus"));
        let tooltip_id = self
            .tooltip
            .is_some()
            .then(|| ElementId::from((self.id.clone(), "tooltip")));
        let mut button = gpui_base::Button::new(self.id)
            .group(GROUP)
            .disabled(disabled)
            .selected(expanded)
            .relative()
            .flex_none()
            .gap(px(gap))
            .rounded(px(r))
            .border_1()
            .border_color(gpui::transparent_black())
            .whitespace_nowrap()
            .text_size(px(text_size))
            .line_height(px(line_height))
            .font_weight(weight);
        if let Some(width) = self.max_width {
            button = button.max_w(px(width)).min_w(px(0.0)).flex_shrink(1.0);
        }
        button = if link_inline {
            button
        } else if square {
            button.h(px(height)).w(px(height))
        } else {
            button.h(px(height)).pl(px(pad_l)).pr(px(pad_r))
        };
        // A button is named by its words unless told otherwise: gpui names
        // no node from its child text, so a labelled button read as unnamed.
        if let Some(label) = self.accessibility_label.or_else(|| self.label.clone()) {
            button = button.accessibility_label(label);
        }
        if let Some(description) = self.accessibility_description {
            button = button.aria_description(description);
        }
        // Keyboard focus shows the kit's ring, drawn outside the border as an
        // outline of its own so every variant keeps its shadows (gpui-base
        // only fades a focused button, which no one can see). The handle is a
        // tab stop; a caller's own (first run's autofocus) is used as given.
        let focus = match self.track_focus.clone() {
            Some(handle) => handle,
            None => window
                .use_keyed_state(focus_id, cx, |_, cx| cx.focus_handle().tab_stop(true))
                .read(cx)
                .clone(),
        };
        if focus.is_focused(window) && window.last_input_was_keyboard() {
            button = button.child(chrome::ring_outline(t.ring, r));
        }
        button = button.track_focus(&focus);
        if let Some((text, tooltip_id)) = self.tooltip.zip(tooltip_id) {
            // GPUI keeps a shown tooltip's view until the pointer leaves, so
            // the tooltip reads the button's words as they are now: a press
            // that changes them (the theme button) updates it at once.
            let words = window.use_keyed_state(tooltip_id, cx, |_, _| text.clone());
            if *words.read(cx) != text {
                // No notify: this render is the frame the tooltip draws in.
                words.update(cx, |words, _| *words = text);
            }
            button = button.tooltip(crate::tooltip::live_tooltip(words, self.tooltip_action));
        }
        if let Some(on_click) = self.on_click {
            button = button.on_click(move |event, window, cx| on_click(event, window, cx));
        }

        // The words and icons, over every layer.
        let truncates = self.max_width.is_some();
        let content = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(gap))
            .when(truncates, |content| content.min_w(px(0.0)))
            .children(self.leading_icon.map(|name| icon(name, icon_px, hsla(ink))))
            .children(self.label.map(|label| {
                if truncates {
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .child(label)
                        .into_any_element()
                } else {
                    label.into_any_element()
                }
            }))
            .children(self.children)
            .children(
                self.trailing_icon
                    .map(|name| icon(name, icon_px, hsla(ink))),
            );

        match self.variant {
            ButtonVariant::Default | ButtonVariant::Record | ButtonVariant::GoLive => {
                let Some(metal) = metal_of(t, self.variant, self.lit) else {
                    unreachable!("a metal variant")
                };
                if disabled {
                    // Flat: no image, the edge only, pre-blended.
                    button
                        .bg(hsla(fade(metal.flat)))
                        .shadow(vec![edge(with_alpha(t.chrome_edge, 0.5))])
                        .text_color(hsla(fade(metal.ink)))
                        .child(content)
                } else {
                    let lit_glow = self.variant == ButtonVariant::Record && self.lit;
                    // Under a contrast theme Default's metal is `ButtonFace`,
                    // the window's own colour, with no shadow: its edge is
                    // `ButtonText`, as Windows draws a button. Record and Go
                    // Live are filled and need none.
                    let edge = (self.variant == ButtonVariant::Default && is_forced(t))
                        .then_some(t.secondary_foreground);
                    button
                        .when_some(edge, |button, edge| button.border_color(hsla(edge)))
                        .bg(hsla(metal.flat))
                        .shadow(chrome::shadows(metal.shadow))
                        .active(|style| style.shadow(chrome::shadows(t.chrome_pressed_shadow)))
                        .text_color(hsla(metal.ink))
                        // A lit Record's tally glow: 0 0 12px 1px at 85%.
                        // Steady: GPUI has no compositor-side opacity loop,
                        // and redrawing the window per frame for a breath
                        // costs what S0.4 measured (24 % of a core).
                        .when(lit_glow, |button| {
                            button.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full()
                                    .rounded(px(r))
                                    .shadow(vec![box_shadow(&Shadow {
                                        inset: false,
                                        x: 0.0,
                                        y: 0.0,
                                        blur: 12.0,
                                        spread: 1.0,
                                        color: with_alpha(t.chrome_led_glow, 0.85),
                                    })]),
                            )
                        })
                        .child(chrome::metal(metal.stops, [r; 4], Direction::Down))
                        // Pressed: the metal turns concave.
                        .child(
                            div()
                                .id("pressed")
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .invisible()
                                .group_active(GROUP, |style| style.visible())
                                .child(chrome::metal(metal.stops, [r; 4], Direction::Up)),
                        )
                        // Hover: the lift over the metal.
                        .child(
                            chrome::layer(metal.lift, r)
                                .invisible()
                                .group_hover(GROUP, |style| style.visible()),
                        )
                        .child(content)
                }
            }
            ButtonVariant::Solid => button
                .bg(hsla(fade(if expanded {
                    with_alpha(t.primary, 0.85)
                } else {
                    t.primary
                })))
                .text_color(hsla(fade(t.primary_foreground)))
                .hover(|style| style.bg(hsla(with_alpha(t.primary, 0.85))))
                .active(|style| style.bg(hsla(with_alpha(t.primary, 0.75))))
                .child(content),
            ButtonVariant::Secondary => {
                if disabled {
                    button
                        .border_color(hsla(fade(t.chip_rim)))
                        .bg(hsla(fade(t.chip_fill_bottom)))
                        .text_color(hsla(fade(t.secondary_foreground)))
                        .child(content)
                } else {
                    // The chip glass (`glass-chip`).
                    button
                        .border_color(hsla(t.chip_rim))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(hsla(t.chip_fill_top), 0.0),
                            linear_color_stop(hsla(t.chip_fill_bottom), 1.0),
                        )
                        .color_space(ColorSpace::Oklab))
                        .shadow(crate::badge::chip_shadows(t))
                        .text_color(hsla(t.secondary_foreground))
                        .hover(|style| style.bg(hsla(t.secondary)))
                        .child(content)
                }
            }
            ButtonVariant::Outline => button
                .when(expanded, |button| button.bg(hsla(t.muted)))
                .border_color(hsla(fade(t.border)))
                .text_color(hsla(fade(t.foreground)))
                .hover(|style| style.bg(hsla(t.muted)))
                .child(content),
            ButtonVariant::Ghost => {
                let hover = if is_dark(t) {
                    with_alpha(t.muted, 0.5)
                } else {
                    t.muted
                };
                button
                    .when(expanded, |button| button.bg(hsla(hover)))
                    .text_color(hsla(fade(t.foreground)))
                    .hover(|style| style.bg(hsla(hover)))
                    .child(content)
            }
            ButtonVariant::Destructive => {
                let (rest, hover) = if is_dark(t) { (0.2, 0.3) } else { (0.1, 0.2) };
                button
                    .bg(hsla(fade(with_alpha(t.destructive, rest))))
                    .text_color(hsla(fade(t.destructive)))
                    .hover(|style| style.bg(hsla(with_alpha(t.destructive, hover))))
                    .child(content)
            }
            ButtonVariant::Link => button
                .text_color(hsla(fade(t.primary)))
                .hover(|style| style.underline())
                .child(content),
            ButtonVariant::Chromatic => {
                chromatic(button, t, ground, moving, disabled, r).child(content)
            }
        }
    }
}

/// The ring's bands turn once per 9 s clockwise; the glints 1.5 turns per
/// 9 s the other way, as `--chrome-chromatic-flow` turns them.
const BANDS_TURN: Duration = Duration::from_secs(9);
const GLINTS_TURN: Duration = Duration::from_secs(6);

/// `chrome-chromatic`: the ring (bands and glints, each a turning sprite),
/// its sheen, the face inside 2 px, the face's recess, and the rim.
fn chromatic(
    button: gpui_base::Button,
    t: &'static Theme,
    ground: Color,
    moving: bool,
    disabled: bool,
    r: f32,
) -> gpui_base::Button {
    if disabled {
        return button
            .bg(hsla(faded_over(
                t.chrome_chromatic_face_stops[0].color,
                ground,
                0.5,
            )))
            .shadow(vec![edge(with_alpha(t.chrome_edge, 0.5))])
            .text_color(hsla(faded_over(t.foreground, ground, 0.5)));
    }
    // The masks are cached by name. A contrast theme's bands and glints are
    // all clear, whichever theme it is, so they share one name of their own.
    let key = if is_forced(t) {
        "forced"
    } else if is_dark(t) {
        "dark"
    } else {
        "light"
    };
    let period = |stops: &[Stop]| stops.last().map_or(1.0, |stop| stop.at.max(0.01));
    let bands = t.chrome_chromatic_bands;
    let glints = t.chrome_chromatic_glints;
    let band_mask = conic_mask(&format!("bands-{key}"), move |turn| {
        sample(bands, turn.rem_euclid(period(bands)))[0]
    });
    let white_mask = conic_mask(&format!("glints-white-{key}"), move |turn| {
        let [r, _, _, a] = sample(glints, turn.rem_euclid(period(glints)));
        a * r
    });
    let black_mask = conic_mask(&format!("glints-black-{key}"), move |turn| {
        let [r, _, _, a] = sample(glints, turn.rem_euclid(period(glints)));
        a * (1.0 - r)
    });
    let sheen = t.chrome_chromatic_sheen;
    let (rim, edge_color) = (t.chrome_chromatic_rim, t.chrome_edge);
    let shadows: Vec<_> = t
        .chrome_chromatic_shadow
        .iter()
        .filter(|shadow| !shadow.inset && shadow.blur > 0.0)
        .map(box_shadow)
        .collect();
    button
        .text_color(hsla(t.foreground))
        .shadow(shadows)
        // The ring: the bands over black, then the glints.
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .overflow_hidden()
                .bg(hsla(MASK_BLACK))
                .child(ring_sprite(band_mask, MASK_WHITE, BANDS_TURN, true, moving))
                .child(ring_sprite(
                    white_mask,
                    MASK_WHITE,
                    GLINTS_TURN,
                    false,
                    moving,
                ))
                .child(ring_sprite(
                    black_mask,
                    MASK_BLACK,
                    GLINTS_TURN,
                    false,
                    moving,
                )),
        )
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    paint_corners(window, bounds, r, ground);
                    chrome::paint_metal(window, bounds, sheen, [r; 4], Direction::Down);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        // The face, inside the 2 px ring, with the recess under its top.
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(2.0))
                .right(px(2.0))
                .bottom(px(2.0))
                .child(chrome::metal(
                    t.chrome_chromatic_face_stops,
                    [r - 2.0; 4],
                    Direction::Down,
                ))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(r - 2.0))
                        .shadow(vec![box_shadow(&Shadow {
                            inset: true,
                            x: 0.0,
                            y: 1.0,
                            blur: 3.0,
                            spread: 0.0,
                            color: t.chrome_chromatic_recess,
                        })]),
                ),
        )
        // The rim and the Increase Contrast edge: 1 px rings outside.
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    chrome::paint_ring(window, bounds, r, rim);
                    chrome::paint_ring(window, bounds, r, edge_color);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext,
        Window, div, px, size,
    };

    use super::{Button, ButtonVariant};
    use crate::icon::IconName;

    const LONG: &str = "Grand Theft Auto V: The Criminal Enterprise Starter Pack Edition";

    /// A long label (a Twitch category) on an Outline button with a trailing
    /// icon, with a width cap or without one.
    struct Page {
        max_width: Option<f32>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut button = Button::new("category")
                .label(LONG)
                .variant(ButtonVariant::Outline)
                .icon_end(IconName::CaretDown)
                .child(div().debug_selector(|| "after-label".into()).size(px(1.0)));
            if let Some(width) = self.max_width {
                button = button.max_width(width);
            }
            // A row, so the marked box is as wide as the button (a block
            // would stretch it across the window).
            div().size_full().p(px(8.0)).flex().items_start().child(
                div()
                    .debug_selector(|| "button".into())
                    .flex()
                    .child(button),
            )
        }
    }

    fn button_width(max_width: Option<f32>, cx: &mut TestAppContext) -> (f32, f32) {
        let (_, window) = cx.add_window_view(|_, _| Page { max_width });
        window.simulate_resize(size(px(1200.0), px(200.0)));
        window.run_until_parked();
        let button = window.debug_bounds("button").expect("the button");
        let after = window.debug_bounds("after-label").expect("the label's end");
        (
            f32::from(button.size.width),
            f32::from(after.right() - button.left()),
        )
    }

    /// The Destinations category trigger: a long chosen category ran past
    /// its row. With a cap the button holds it, and what follows the label
    /// (the trailing icon's side) stays inside: the label ends in an
    /// ellipsis instead.
    #[gpui::test]
    fn a_capped_button_truncates_its_label(cx: &mut TestAppContext) {
        let (width, end) = button_width(Some(160.0), cx);
        assert!(width <= 160.0, "the button holds its cap: {width}");
        assert!(end <= width, "the content stays inside: {end} of {width}");
    }

    /// No cap, no change: the button is as wide as its words.
    #[gpui::test]
    fn an_uncapped_button_fits_its_words(cx: &mut TestAppContext) {
        let (width, _) = button_width(None, cx);
        assert!(width > 300.0, "the whole label shows: {width}");
    }
}
