//! Which column of the token table a window draws, and the small bridges
//! from the generated tokens to GPUI's types.

use std::{cell::RefCell, panic::Location};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FontWeight, Global, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, Styled, Window, WindowAppearance, px, rgba,
};

use crate::tokens::{Color, Theme, text::TextStyle};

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
pub fn is_dark(theme: &Theme) -> bool {
    theme.glass_solid == crate::tokens::DARK.glass_solid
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

    /// The tokens for this appearance.
    pub fn theme(self) -> &'static Theme {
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
