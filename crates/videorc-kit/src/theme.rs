//! Which column of the token table a window draws, and the small bridges
//! from the generated tokens to GPUI's types.

use std::{
    cell::RefCell,
    panic::Location,
    sync::{
        Mutex,
        atomic::{AtomicPtr, Ordering},
    },
};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FontWeight, Global, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, Styled, Window, WindowAppearance, px, rgba,
};

use crate::tokens::{Color, Stop, Theme, text::TextStyle};

/// Whether the system asks for more contrast. The app keeps it current
/// from the OS, a forced look winning (`app::contrast`, #2990); without it,
/// contrast is normal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IncreaseContrast(pub bool);

impl Global for IncreaseContrast {}

/// Whether the system asks for less motion. The app keeps it current from
/// the platform layer; anything that turns or breathes holds still under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReduceMotion(pub bool);

impl Global for ReduceMotion {}

/// Whether motion is allowed now.
pub fn motion(cx: &App) -> bool {
    !cx.try_global::<ReduceMotion>().is_some_and(|it| it.0)
}

/// The app's own light/dark choice (the Settings theme, a screenshot's
/// forced look), or `None` to follow the window. macOS also takes it as the
/// window's appearance; Linux (and any platform where a window's appearance
/// can't be set) has only this, so the app sets it on every platform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppearanceOverride(pub Option<WindowAppearance>);

impl Global for AppearanceOverride {}

/// A Windows contrast theme's system colours (`GetSysColor`), as
/// `0xRRGGBBAA`: what Chromium's forced colours paint a page with. Named as
/// CSS names them: `Canvas` is `window`, `CanvasText` `window_text`,
/// `LinkText` `hotlight`, `ButtonFace` and `ButtonText` the buttons'.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SystemColors {
    pub window: Color,
    pub window_text: Color,
    pub highlight: Color,
    pub highlight_text: Color,
    pub hotlight: Color,
    pub button_face: Color,
    pub button_text: Color,
}

/// The forced palette every Increase Contrast appearance draws while a
/// platform contrast theme is on (Windows' Night sky, Desert…), or `None`.
/// Process-wide, as the OS setting is; the app keeps it current
/// ([`set_forced_colors`]) and refreshes its windows. An atomic pointer, so
/// a render's read takes no lock; null for none, else a theme leaked into
/// [`FORCED_THEMES`], which is never freed.
static FORCED: AtomicPtr<Theme> = AtomicPtr::new(std::ptr::null_mut());

/// One leaked theme per palette ever shown: a contrast theme switch is rare,
/// and a palette shown again reuses its theme.
static FORCED_THEMES: Mutex<Vec<(SystemColors, &'static Theme)>> = Mutex::new(Vec::new());

/// Draws every Increase Contrast appearance in `colors` (a platform contrast
/// theme on), or in the stylesheet's tokens again (`None`). True when it
/// changed; the caller refreshes its windows.
pub fn set_forced_colors(colors: Option<SystemColors>) -> bool {
    let next = colors.map(|colors| {
        let mut themes = FORCED_THEMES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((_, theme)) = themes.iter().find(|(known, _)| *known == colors) {
            return *theme;
        }
        let theme: &'static Theme = Box::leak(Box::new(forced_theme(&colors)));
        themes.push((colors, theme));
        theme
    });
    let next = next.map_or(std::ptr::null_mut(), |theme| {
        std::ptr::from_ref(theme).cast_mut()
    });
    FORCED.swap(next, Ordering::AcqRel) != next
}

/// The forced palette in use, if any.
pub fn forced_colors() -> Option<&'static Theme> {
    let forced = FORCED.load(Ordering::Acquire);
    // SAFETY: `FORCED` holds null or a `&'static Theme` from
    // `set_forced_colors`, leaked and never freed or written through.
    unsafe { forced.cast_const().as_ref() }
}

/// Whether `theme` is the forced palette in use: a control told only by its
/// fill (a switch's track) draws Windows' own contrast form there.
pub fn is_forced(theme: &Theme) -> bool {
    forced_colors().is_some_and(|forced| std::ptr::eq(forced, theme))
}

/// The tokens in a contrast theme's system colours, as Chromium's forced
/// colours repaint a page (Electron's look under a Windows contrast theme):
/// every ground is `Canvas`, text and edges `CanvasText`, buttons and chrome
/// `ButtonFace` with `ButtonText`, links and the clip zone `LinkText`. Where
/// the page told a state by its fill alone (a selected segment or row, a
/// primary action, the focus ring) it is `Highlight` with `HighlightText`,
/// which forced colours would have flattened. A hovered or chosen row keeps
/// its text and is told by a wash of `Highlight` over `Canvas` ([`wash`]):
/// rows set their own inks, and `CanvasText` on a pale `Highlight` (Night
/// sky's lilac) would not read. Gradients are one flat colour, and there are
/// no shadows, glows or glints.
pub fn forced_theme(c: &SystemColors) -> Theme {
    let clear = c.window & 0xffff_ff00;
    let wash = wash(c);
    let flat = |color: Color| -> &'static [Stop] {
        Box::leak(Box::new([Stop { color, at: 0.0 }, Stop { color, at: 1.0 }]))
    };
    Theme {
        scrollbar_thumb: c.window_text,
        scrollbar_thumb_hover: c.highlight,
        scrollbar_thumb_ring: c.window,
        background: c.window,
        foreground: c.window_text,
        card: c.window,
        card_foreground: c.window_text,
        popover: c.window,
        popover_foreground: c.window_text,
        primary: c.highlight,
        primary_foreground: c.highlight_text,
        secondary: c.button_face,
        secondary_foreground: c.button_text,
        muted: c.window,
        muted_foreground: c.window_text,
        accent: wash,
        accent_foreground: c.window_text,
        accent_pressed: wash,
        subtle: c.window_text,
        destructive: c.window_text,
        destructive_foreground: c.window,
        live: c.window_text,
        live_foreground: c.window,
        success: c.window_text,
        success_foreground: c.window,
        warning: c.window_text,
        warning_foreground: c.window,
        info: c.hotlight,
        info_foreground: c.window,
        member: c.window_text,
        member_foreground: c.window,
        reward: c.window_text,
        border: c.window_text,
        input: c.window,
        ring: c.highlight,
        sidebar: c.window,
        sidebar_foreground: c.window_text,
        sidebar_primary: c.highlight,
        sidebar_primary_foreground: c.highlight_text,
        sidebar_accent: wash,
        sidebar_accent_foreground: c.window_text,
        sidebar_border: c.window_text,
        sidebar_ring: c.highlight,
        glass_base: c.window,
        glass_cover_sidebar: 1.0,
        glass_cover_work: 1.0,
        glass_solid: c.window,
        glass_float: c.window,
        glass_float_dialog: c.window,
        glass_float_tooltip: c.window,
        glass_float_rim: c.window_text,
        glass_float_drop: &[],
        glass_float_dialog_drop: &[],
        chip_fill_top: c.button_face,
        chip_fill_bottom: c.button_face,
        chip_rim: c.button_text,
        chip_highlight: c.button_face,
        chip_drop: clear,
        chip_tint_top: 0.0,
        chip_tint_bottom: 0.0,
        chip_tint_rim: 1.0,
        chip_tint_ink: 1.0,
        chip_tint_ink_base: c.button_text,
        chip_dot_glow: 0.0,
        keycap_fill_top: c.button_face,
        keycap_fill_bottom: c.button_face,
        keycap_rim: c.button_text,
        keycap_highlight: c.button_face,
        keycap_base: c.button_face,
        chrome_fill_stops: flat(c.button_face),
        chrome_fill_flat: c.button_face,
        chrome_fill_ink: c.button_text,
        chrome_fill_hi: c.button_face,
        chrome_fill_lo: c.button_face,
        chrome_fill_drop: clear,
        chrome_fill_lift: clear,
        chrome_press: wash,
        chrome_plate_top: c.button_face,
        chrome_plate_bottom: c.button_face,
        chrome_plate_hi: c.button_face,
        chrome_plate_rim: c.button_text,
        chrome_bead_stops: flat(c.button_text),
        chrome_bead_drop: clear,
        chrome_bead_ink_stops: flat(c.button_face),
        chrome_bead_ink_drop: clear,
        // Record off: `ButtonFace` is `Window` in every contrast theme, so
        // its `Window` ink would vanish. It is the inverted plate instead,
        // `WindowText` with `Window` ink; lit, `Highlight` with
        // `HighlightText` ink (`button::record_ink`).
        chrome_led_off_stops: flat(c.window_text),
        chrome_led_off_flat: c.window_text,
        chrome_led_stops: flat(c.highlight),
        chrome_led_flat: c.highlight,
        chrome_led_hi: c.highlight,
        chrome_led_lo: c.highlight,
        chrome_led_drop: clear,
        chrome_led_lift: clear,
        chrome_led_glow: clear,
        chrome_copper_stops: flat(c.highlight),
        chrome_copper_flat: c.highlight,
        chrome_copper_ink: c.highlight_text,
        chrome_copper_hi: c.highlight,
        chrome_copper_lo: c.highlight,
        chrome_copper_drop: clear,
        chrome_copper_lift: clear,
        chrome_edge: c.window_text,
        chrome_chromatic_face_stops: flat(c.button_face),
        chrome_chromatic_bands: flat(clear),
        chrome_chromatic_recess: c.button_face,
        chrome_chromatic_rim: c.button_text,
        chrome_chromatic_lift: clear,
        // A chat row's text keeps `WindowText`, so its plate is the wash.
        chrome_row_live_top: wash,
        chrome_row_live_bottom: wash,
        chrome_row_live_hi: wash,
        chrome_row_member_top: wash,
        chrome_row_member_bottom: wash,
        chrome_row_member_hi: wash,
        chrome_row_rim: c.window_text,
        chrome_row_lift: clear,
        knob: c.button_text,
        knob_ring: c.button_face,
        video_ground: c.window,
        video_ground_foreground: c.window_text,
        video_ground_muted: c.window_text,
        glass_cover_body: 1.0,
        glass_window: c.window,
        glass_sidebar: c.window,
        glass_content: c.window,
        chrome_fill_shadow: &[],
        chrome_led_shadow: &[],
        chrome_copper_shadow: &[],
        chrome_pressed_shadow: &[],
        chrome_chromatic_glints: flat(clear),
        chrome_chromatic_sheen: flat(clear),
        chrome_chromatic_shadow: &[],
        chrome_chromatic_pressed_shadow: &[],
        meter_ok: c.window_text,
        meter_warn: c.highlight,
        meter_clip: c.hotlight,
        meter_ok_foreground: c.window,
        meter_warn_foreground: c.highlight_text,
        meter_clip_foreground: c.window,
        channel_mute: c.highlight,
        channel_solo: c.highlight,
        channel_monitor: c.highlight,
        // The toggle lays a faint `Highlight` over `Window`, not an opaque
        // one: its ink stays `WindowText`.
        channel_mute_foreground: c.window_text,
        channel_solo_foreground: c.window_text,
        channel_monitor_foreground: c.window_text,
        inset: c.window,
    }
}

/// The appearance `window` shows now: the app's own choice when it made one,
/// else the window's.
pub fn current(window: &Window, cx: &App) -> Appearance {
    let increase_contrast = cx.try_global::<IncreaseContrast>().is_some_and(|it| it.0);
    let appearance = cx
        .try_global::<AppearanceOverride>()
        .and_then(|forced| forced.0)
        .unwrap_or_else(|| window.appearance());
    Appearance::of(appearance, increase_contrast)
}

/// The theme a component draws with: the one it was given (the gallery
/// draws every appearance in one window), or its window's.
pub fn resolve(given: Option<Appearance>, window: &Window, cx: &App) -> &'static Theme {
    given.unwrap_or_else(|| current(window, cx)).theme()
}

/// Whether `theme` is one of the dark columns (dark, or dark with
/// Increase Contrast): the stylesheet's `dark:` variants.
/// The stock columns' grounds are #070707 and #FAFAFA, and a forced
/// palette's is its `Window`, so one read of the ground answers for all:
/// dark when it is (Night sky, Aquatic, Dusk).
pub fn is_dark(theme: &Theme) -> bool {
    luminance(theme.background) < 0.5
}

/// A hovered or chosen row's plate: a third of `Highlight` over `Window`,
/// or less where the text on it would read worse than WCAG's 4.5:1 (a user
/// can edit a contrast theme's colours: a grey `WindowText` under a white
/// `Highlight`). Its text is `WindowText`, or `ButtonText` on a pressed
/// metal (`chrome_press`). Each ink is held to its own goal: 4.5:1, or what
/// it reads on `Window` where an edited palette gives it less there, so one
/// ink's low contrast never lets the other's fall. With no wash that keeps
/// both, the plate is `Window`.
fn wash(c: &SystemColors) -> Color {
    let inks =
        [c.window_text, c.button_text].map(|ink| (ink, contrast_ratio(c.window, ink).min(4.5)));
    [1.0 / 3.0, 1.0 / 4.0, 1.0 / 6.0, 1.0 / 8.0, 1.0 / 12.0]
        .into_iter()
        .map(|amount| mix(c.window, c.highlight, amount))
        .find(|&plate| {
            inks.iter()
                .all(|&(ink, goal)| contrast_ratio(plate, ink) >= goal)
        })
        .unwrap_or(c.window)
}

/// WCAG's contrast ratio of two colours, 1 to 21; alpha ignored.
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// `from` moved `amount` of the way to `to`, channel by channel; opaque.
fn mix(from: Color, to: Color, amount: f32) -> Color {
    let channel = |shift: u32| {
        let (a, b) = (
            ((from >> shift) & 0xff) as f32,
            ((to >> shift) & 0xff) as f32,
        );
        ((a + (b - a) * amount).round() as u32).min(0xff) << shift
    };
    channel(24) | channel(16) | channel(8) | 0xff
}

/// `color`'s relative luminance (WCAG), 0 for black to 1 for white; alpha
/// ignored.
pub fn luminance(color: Color) -> f32 {
    let channel = |shift: u32| {
        let value = ((color >> shift) & 0xff) as f32 / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(24) + 0.7152 * channel(16) + 0.0722 * channel(8)
}

/// `color` with its alpha scaled by `factor`: CSS's
/// `color-mix(in oklch, color X%, transparent)`.
pub fn with_alpha(color: Color, factor: f32) -> Color {
    let alpha = ((color & 0xff) as f32 * factor.clamp(0.0, 1.0)).round() as u32;
    (color & 0xffff_ff00) | alpha.min(0xff)
}

/// The system UI font on every platform: SF on macOS, Segoe UI on Windows,
/// the desktop's sans on Linux. It is the stylesheet's `--font-sans` stack
/// (`-apple-system`, `Segoe UI`, `system-ui`) in GPUI's own words.
pub const FONT: &str = ".SystemUIFont";

/// The monospace face (`--font-mono`: `ui-monospace`, SF Mono, Menlo) in a
/// family GPUI can load. GPUI loads families by name and finds neither the
/// CSS keyword nor SF Mono (hidden on macOS), so `font::MONO[0]` draws the
/// system sans; this takes each platform's own mono, as gpui-base does.
pub const FONT_MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(target_os = "windows") {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};

/// One appearance: light or dark, with or without Increase Contrast.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Appearance {
    pub dark: bool,
    pub increase_contrast: bool,
}

impl Appearance {
    pub const DARK: Appearance = Appearance {
        dark: true,
        increase_contrast: false,
    };
    pub const LIGHT: Appearance = Appearance {
        dark: false,
        increase_contrast: false,
    };
    pub const DARK_INCREASE_CONTRAST: Appearance = Appearance {
        dark: true,
        increase_contrast: true,
    };
    pub const LIGHT_INCREASE_CONTRAST: Appearance = Appearance {
        dark: false,
        increase_contrast: true,
    };

    /// Every appearance, dark first: the gallery's columns in order.
    pub const ALL: [Appearance; 4] = [
        Appearance::DARK,
        Appearance::LIGHT,
        Appearance::DARK_INCREASE_CONTRAST,
        Appearance::LIGHT_INCREASE_CONTRAST,
    ];

    /// The appearance a window shows. GPUI reports light or dark; Increase
    /// Contrast comes from the platform layer.
    pub fn of(window: WindowAppearance, increase_contrast: bool) -> Appearance {
        Appearance {
            dark: matches!(
                window,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
            increase_contrast,
        }
    }

    /// The tokens for this appearance: under a platform contrast theme an
    /// Increase Contrast appearance draws its forced palette
    /// ([`set_forced_colors`]); a look forced without Increase Contrast keeps
    /// the stylesheet's.
    pub fn theme(self) -> &'static Theme {
        if self.increase_contrast
            && let Some(forced) = forced_colors()
        {
            return forced;
        }
        Theme::get(self.dark, self.increase_contrast)
    }

    /// How the gallery names it.
    pub fn name(self) -> &'static str {
        match (self.dark, self.increase_contrast) {
            (true, false) => "Dark",
            (false, false) => "Light",
            (true, true) => "Dark, Increase Contrast",
            (false, true) => "Light, Increase Contrast",
        }
    }
}

/// A token colour as GPUI paints it.
pub fn hsla(color: Color) -> Hsla {
    rgba(color).into()
}

/// `color` faded to `opacity` over an opaque `ground`, blended in sRGB as
/// Chromium composites a faded group. A disabled control paints these
/// colours at full opacity: GPUI would fade each layer on its own and drop
/// the label into its fill.
pub fn faded_over(color: Color, ground: Color, opacity: f32) -> Color {
    let alpha = (color & 0xff) as f32 / 255.0 * opacity.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let top = ((color >> shift) & 0xff) as f32;
        let bottom = ((ground >> shift) & 0xff) as f32;
        ((top * alpha + bottom * (1.0 - alpha)).round() as u32).min(0xff)
    };
    (channel(24) << 24) | (channel(16) << 16) | (channel(8) << 8) | 0xff
}

thread_local! {
    /// The fills of the floating surfaces being drawn, innermost last.
    static GROUNDS: RefCell<Vec<Color>> = const { RefCell::new(Vec::new()) };
}

/// The opaque colour a control stands on, for its disabled pre-blend: the
/// one it was given (`.ground()`) always wins; else the fill of the floating
/// surface drawing it (a dialog, a popover, a menu, a select's list, a
/// tooltip), as Chromium fades a disabled button over whatever is under it;
/// else the window's solid.
pub fn ground(explicit: Option<Color>, theme: &Theme) -> Color {
    explicit
        .or_else(ambient_ground)
        .unwrap_or(theme.glass_solid)
}

/// The fill of the innermost floating surface being drawn, if any.
pub fn ambient_ground() -> Option<Color> {
    GROUNDS.with(|grounds| grounds.borrow().last().copied())
}

/// Runs `draw` with `ground` as the ambient ground, and puts the outer one
/// back after, even if `draw` panics. `ground` must be opaque: `faded_over`
/// blends over it as if nothing showed through.
pub fn with_ground<R>(ground: Color, draw: impl FnOnce() -> R) -> R {
    debug_assert_eq!(
        ground & 0xff,
        0xff,
        "an ambient ground must be opaque, got {ground:#010x}"
    );
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            GROUNDS.with(|grounds| grounds.borrow_mut().pop());
        }
    }
    GROUNDS.with(|grounds| grounds.borrow_mut().push(ground));
    let _restore = Restore;
    draw()
}

/// `child`, drawn with `ground` as the ambient ground: what it renders, lays
/// out, prepaints and paints fades over `ground`, and nothing outside it
/// does. A surface opened from inside (a popover in a dialog) is its own
/// scope, so it stands on its own fill. Its layout is the child's.
pub struct GroundScope {
    ground: Color,
    child: AnyElement,
}

/// Scopes `child` to `ground` (see [`GroundScope`]).
pub fn ground_scope(ground: Color, child: impl IntoElement) -> GroundScope {
    GroundScope {
        ground,
        child: child.into_any_element(),
    }
}

impl Element for GroundScope {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = &mut self.child;
        (
            with_ground(self.ground, || child.request_layout(window, cx)),
            (),
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        with_ground(self.ground, || child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        with_ground(self.ground, || child.paint(window, cx));
    }
}

/// Text from the type scale: one call sets the size, line height and weight.
pub trait TypeScale: Styled + Sized {
    fn type_scale(self, style: TextStyle) -> Self {
        self.text_size(px(style.size))
            .line_height(px(style.line_height))
            .font_weight(FontWeight(style.weight))
    }
}

impl<E: Styled> TypeScale for E {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{DARK, LIGHT, text};

    /// Windows 11's Night sky and Desert, as `GetSysColor` reads them.
    const NIGHT_SKY: SystemColors = SystemColors {
        window: 0x000000ff,
        window_text: 0xffffffff,
        highlight: 0xd6b4fdff,
        highlight_text: 0x2b2b2bff,
        hotlight: 0x75e9fcff,
        button_face: 0x000000ff,
        button_text: 0xffee32ff,
    };
    const DESERT: SystemColors = SystemColors {
        window: 0xfffaefff,
        window_text: 0x3d3d3dff,
        highlight: 0x903909ff,
        highlight_text: 0xfff5e3ff,
        hotlight: 0x1c5e75ff,
        button_face: 0xfffaefff,
        button_text: 0x202020ff,
    };
    /// Windows' `hcblack.theme`.
    const AQUATIC: SystemColors = SystemColors {
        window: 0x202020ff,
        window_text: 0xffffffff,
        highlight: 0x8ee3f0ff,
        highlight_text: 0x263b50ff,
        hotlight: 0x75e9fcff,
        button_face: 0x202020ff,
        button_text: 0xffffffff,
    };
    /// Windows' `hc1.theme`.
    const DUSK: SystemColors = SystemColors {
        window: 0x2d3236ff,
        window_text: 0xffffffff,
        highlight: 0xa1bfdeff,
        highlight_text: 0x212d3bff,
        hotlight: 0x70ebdeff,
        button_face: 0x2d3236ff,
        button_text: 0xb6f6f0ff,
    };
    /// Windows 11's four contrast themes, as their `.theme` files set them.
    const PALETTES: [SystemColors; 4] = [NIGHT_SKY, DESERT, AQUATIC, DUSK];

    fn contrast(a: Color, b: Color) -> f32 {
        contrast_ratio(a, b)
    }

    /// A user's edit of a contrast theme: grey text, a white `Highlight` and
    /// a black ground (CodeRabbit's case on TheOrcDev/videorc#3072).
    const GREY_ON_BLACK: SystemColors = SystemColors {
        window: 0x000000ff,
        window_text: 0x959595ff,
        highlight: 0xffffffff,
        highlight_text: 0x000000ff,
        hotlight: 0x75e9fcff,
        button_face: 0x000000ff,
        button_text: 0x959595ff,
    };
    /// The same with black `ButtonText` on a white `ButtonFace`: its inks
    /// differ, and `ButtonText` reads 1:1 on `Window`.
    const GREY_ON_BLACK_BLACK_BUTTONS: SystemColors = SystemColors {
        button_face: 0xffffffff,
        button_text: 0x000000ff,
        ..GREY_ON_BLACK
    };
    /// Another: navy `Highlight` with white `HighlightText` on black.
    const NAVY_SELECTION: SystemColors = SystemColors {
        window: 0x000000ff,
        window_text: 0xffffffff,
        highlight: 0x000080ff,
        highlight_text: 0xffffffff,
        hotlight: 0x75e9fcff,
        button_face: 0x000000ff,
        button_text: 0xffffffff,
    };

    /// The wash keeps a third of `Highlight` where its text reads, and
    /// takes less where an edited palette's would not.
    #[test]
    fn the_wash_gives_way_where_its_text_would_not_read() {
        for colors in PALETTES {
            assert_eq!(
                forced_theme(&colors).accent,
                mix(colors.window, colors.highlight, 1.0 / 3.0),
                "a stock theme keeps a third"
            );
        }
        let t = forced_theme(&GREY_ON_BLACK);
        assert!(contrast(t.chrome_row_live_top, t.foreground) >= 4.5);
        assert!(contrast(t.chrome_press, t.secondary_foreground) >= 4.5);
        assert_ne!(t.accent, t.background, "still told from the window");
        // Each ink to its own goal: `ButtonText` reading 1:1 on `Window`
        // does not let the rows' `WindowText` fall under 4.5:1.
        let t = forced_theme(&GREY_ON_BLACK_BLACK_BUTTONS);
        assert!(contrast(t.chrome_row_live_top, t.foreground) >= 4.5);
        assert!(contrast(t.accent, t.accent_foreground) >= 4.5);
        assert_ne!(t.accent, t.background, "still told from the window");
    }

    /// Record's ink in a forced palette: `Window` on its idle `WindowText`
    /// plate, `HighlightText` on its lit `Highlight`.
    #[test]
    fn a_lit_record_takes_the_selection_ink() {
        for colors in PALETTES.into_iter().chain([NAVY_SELECTION, GREY_ON_BLACK]) {
            let t = forced_theme(&colors);
            assert!(contrast(t.chrome_led_off_flat, t.live_foreground) >= 4.5);
            assert_eq!(
                (t.chrome_led_flat, t.primary_foreground),
                (colors.highlight, colors.highlight_text)
            );
        }
    }

    #[test]
    fn a_forced_palette_paints_in_the_system_colours() {
        let t = forced_theme(&NIGHT_SKY);
        for ground in [
            t.background,
            t.card,
            t.popover,
            t.sidebar,
            t.glass_solid,
            t.input,
        ] {
            assert_eq!(ground, NIGHT_SKY.window);
        }
        for ink in [
            t.foreground,
            t.muted_foreground,
            t.subtle,
            t.card_foreground,
            t.border,
        ] {
            assert_eq!(ink, NIGHT_SKY.window_text);
        }
        assert_eq!((t.primary, t.primary_foreground), (0xd6b4fdff, 0x2b2b2bff));
        // A hovered or chosen row: a third of the lilac over black, white ink.
        assert_eq!((t.accent, t.accent_foreground), (0x473c54ff, 0xffffffff));
        assert_eq!(t.ring, NIGHT_SKY.highlight);
        assert_eq!(
            (t.secondary, t.secondary_foreground),
            (0x000000ff, 0xffee32ff)
        );
        assert_eq!(t.info, NIGHT_SKY.hotlight);
        // A tone is drawn as text on the ground and as a fill under its
        // foreground: both read in the palette.
        assert_eq!(
            (t.destructive, t.destructive_foreground),
            (0xffffffff, 0x000000ff)
        );
        assert_eq!((t.live, t.live_foreground), (0xffffffff, 0x000000ff));
    }

    #[test]
    fn a_hovered_or_chosen_row_still_reads_in_every_palette() {
        for colors in PALETTES {
            let t = forced_theme(&colors);
            for (ground, ink) in [
                (t.accent, t.foreground),
                (t.accent, t.accent_foreground),
                (t.sidebar_accent, t.sidebar_accent_foreground),
                (t.chrome_press, t.secondary_foreground),
            ] {
                assert!(contrast(ground, ink) >= 4.5, "{ground:08x} under {ink:08x}");
            }
            // ...and is told from the ground it sits on.
            assert_ne!(t.accent, t.background);
        }
    }

    #[test]
    fn record_chat_rows_and_channel_toggles_read_in_every_palette() {
        // A fill laid at `alpha` over the window, as `ChannelToggle` does.
        let over = |fill: Color, ground: Color, alpha: f32| -> Color {
            let channel = |c: Color, shift: u32| ((c >> shift) & 0xff) as f32;
            let mix = |shift: u32| {
                (channel(fill, shift) * alpha + channel(ground, shift) * (1.0 - alpha)).round()
                    as u32
            };
            (mix(24) << 24) | (mix(16) << 16) | (mix(8) << 8) | 0xff
        };
        for colors in PALETTES {
            let t = forced_theme(&colors);
            for (ground, ink, what) in [
                (t.chrome_led_off_flat, t.live_foreground, "Record"),
                // Lit, Record draws `primary_foreground` (`button::record_ink`).
                (t.chrome_led_flat, t.primary_foreground, "Record lit"),
                (t.chrome_row_live_top, t.foreground, "a live chat row"),
                (t.chrome_row_member_top, t.foreground, "a member chat row"),
                (
                    over(t.channel_mute, t.background, 0.15),
                    t.channel_mute_foreground,
                    "Mute on",
                ),
                (
                    over(t.channel_solo, t.background, 0.2),
                    t.channel_solo_foreground,
                    "Solo on",
                ),
                (
                    over(t.channel_monitor, t.background, 0.15),
                    t.channel_monitor_foreground,
                    "Monitor on",
                ),
            ] {
                assert!(
                    contrast(ground, ink) >= 4.5,
                    "{what}: {ink:08x} on {ground:08x}"
                );
            }
            // Record off is told from the window it sits on.
            assert!(contrast(t.chrome_led_off_flat, t.background) >= 3.0);
        }
    }

    /// What draws the metal (`ButtonFace`) is the window's own colour under
    /// every contrast theme, so a part told only by its metal takes another
    /// colour there: Progress's and a slider's fill `Highlight`, a Default
    /// button's and a Chrome badge's edge `ButtonText`. Each is told from the
    /// window (WCAG's 3:1 for a control's parts).
    #[test]
    fn metal_parts_are_told_from_the_window_in_every_palette() {
        for colors in PALETTES {
            let t = forced_theme(&colors);
            assert_eq!(t.chrome_fill_flat, t.background, "the metal vanishes");
            for (part, what) in [
                (t.primary, "a Progress or slider fill"),
                (t.secondary_foreground, "a Default button's or badge's edge"),
            ] {
                assert!(
                    contrast(part, t.background) >= 3.0,
                    "{what}: {part:08x} on {:08x}",
                    t.background
                );
            }
        }
    }

    #[test]
    fn a_forced_palette_has_no_gradient_shadow_or_glow() {
        let t = forced_theme(&DESERT);
        for shadows in [
            t.glass_float_drop,
            t.glass_float_dialog_drop,
            t.chrome_fill_shadow,
            t.chrome_led_shadow,
            t.chrome_copper_shadow,
            t.chrome_pressed_shadow,
            t.chrome_chromatic_shadow,
            t.chrome_chromatic_pressed_shadow,
        ] {
            assert!(shadows.is_empty());
        }
        for stops in [
            t.chrome_fill_stops,
            t.chrome_bead_stops,
            t.chrome_led_stops,
            t.chrome_copper_stops,
            t.chrome_chromatic_face_stops,
        ] {
            assert_eq!(stops.len(), 2);
            assert_eq!(stops[0].color, stops[1].color, "one flat colour");
        }
        for clear in [t.chrome_fill_drop, t.chrome_led_glow, t.chip_drop] {
            assert_eq!(clear & 0xff, 0, "no drop or glow");
        }
        assert_eq!(t.chip_dot_glow, 0.0);
    }

    #[test]
    fn a_forced_palette_is_dark_when_its_ground_is() {
        assert!(is_dark(&forced_theme(&NIGHT_SKY)));
        assert!(is_dark(&forced_theme(&AQUATIC)));
        assert!(is_dark(&forced_theme(&DUSK)));
        assert!(!is_dark(&forced_theme(&DESERT)));
        assert!(is_dark(&DARK));
        assert!(is_dark(&crate::tokens::DARK_INCREASE_CONTRAST));
        assert!(!is_dark(&LIGHT));
        assert!(!is_dark(&crate::tokens::LIGHT_INCREASE_CONTRAST));
    }

    #[test]
    fn maps_the_window_appearance() {
        assert_eq!(
            Appearance::of(WindowAppearance::VibrantDark, false),
            Appearance::DARK
        );
        assert_eq!(
            Appearance::of(WindowAppearance::Light, true),
            Appearance::LIGHT_INCREASE_CONTRAST
        );
        assert_eq!(Appearance::DARK.theme(), &DARK);
        assert_eq!(Appearance::LIGHT.theme(), &LIGHT);
    }

    #[test]
    fn the_windows_stand_on_the_solids() {
        // #070707 and #FAFAFA, the S0.4 sheets' grounds.
        assert_eq!(Appearance::DARK.theme().glass_solid, 0x070707ff);
        assert_eq!(Appearance::LIGHT.theme().glass_solid, 0xfafafaff);
        for appearance in Appearance::ALL {
            assert_eq!(appearance.theme().glass_solid & 0xff, 0xff);
        }
    }

    #[test]
    fn fades_over_the_ground() {
        assert_eq!(faded_over(0xffffffff, 0x000000ff, 0.5), 0x808080ff);
        assert_eq!(faded_over(0xffffff80, 0x000000ff, 1.0), 0x808080ff);
        assert_eq!(faded_over(0x123456ff, 0xfafafaff, 0.0), 0xfafafaff);
        assert_eq!(faded_over(0x123456ff, 0xfafafaff, 1.0), 0x123456ff);
    }

    #[test]
    fn stands_on_the_window_solid_outside_any_surface() {
        assert_eq!(ambient_ground(), None);
        assert_eq!(ground(None, &DARK), DARK.glass_solid);
        assert_eq!(ground(None, &LIGHT), LIGHT.glass_solid);
    }

    #[test]
    fn a_surface_opened_inside_another_stands_on_its_own_fill() {
        // A dialog, a popover opened from it, then back in the dialog.
        with_ground(DARK.glass_float_dialog, || {
            assert_eq!(ground(None, &DARK), DARK.glass_float_dialog);
            with_ground(DARK.glass_float, || {
                assert_eq!(ground(None, &DARK), DARK.glass_float);
            });
            assert_eq!(ground(None, &DARK), DARK.glass_float_dialog);
        });
        // Nothing leaks past the dialog.
        assert_eq!(ground(None, &DARK), DARK.glass_solid);
    }

    #[test]
    fn an_explicit_ground_always_wins() {
        with_ground(DARK.glass_float_dialog, || {
            assert_eq!(ground(Some(0x123456ff), &DARK), 0x123456ff);
            assert_eq!(ground(Some(DARK.glass_solid), &DARK), DARK.glass_solid);
        });
        assert_eq!(ground(Some(0x123456ff), &DARK), 0x123456ff);
    }

    #[test]
    fn a_panic_inside_a_surface_does_not_leak_its_ground() {
        let caught = std::panic::catch_unwind(|| {
            with_ground(DARK.glass_float_dialog, || panic!("drawing failed"))
        });
        assert!(caught.is_err());
        assert_eq!(ambient_ground(), None);
    }

    #[test]
    fn every_floating_fill_is_an_opaque_ground() {
        for appearance in Appearance::ALL {
            let t = appearance.theme();
            for fill in [t.glass_float, t.glass_float_dialog, t.glass_float_tooltip] {
                assert_eq!(fill & 0xff, 0xff, "{}: {fill:#010x}", appearance.name());
            }
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "an ambient ground must be opaque")]
    fn a_translucent_ground_fails_loudly() {
        with_ground(0x16161680, || ());
    }

    #[test]
    fn a_disabled_label_in_a_dark_dialog_fades_as_electrons_does() {
        // Electron: opacity-50 over the dialog's glass-float-dialog. The
        // window solid under it would read about 7/255 fainter.
        let in_dialog = with_ground(DARK.glass_float_dialog, || {
            faded_over(DARK.foreground, ground(None, &DARK), 0.5)
        });
        assert_eq!(
            in_dialog,
            faded_over(DARK.foreground, DARK.glass_float_dialog, 0.5)
        );
        assert!((in_dialog >> 24) > (faded_over(DARK.foreground, DARK.glass_solid, 0.5) >> 24));
    }

    #[test]
    fn no_text_below_eleven_px() {
        for style in [text::LABEL, text::SECTION, text::META] {
            assert!(style.size >= 11.0, "{style:?}");
        }
    }
}
