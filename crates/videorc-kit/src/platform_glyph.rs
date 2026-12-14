//! PlatformGlyph (`components/platform-glyph.tsx`): the 30×24 destination
//! mark. YouTube is the official red play mark on the row surface (no tile);
//! X is the partner-kit lockup that follows the theme; every other platform
//! sits on a 24 px tinted chip with its 16 px mark.

use std::sync::Arc;

use gpui::{
    App, Bounds, ElementId, IntoElement, RenderImage, SharedString, Window, canvas, div,
    prelude::*, px,
};

use crate::{
    chat_platform::ChatPlatform,
    chrome,
    icon::{IconName, icon},
    theme::{Appearance, hsla, is_dark, resolve, with_alpha},
    tokens::{Color, Theme, fixed, radius},
};

/// Slot: Electron `h-6 w-7.5` (24 × 30).
const SLOT_W: f32 = 30.0;
const SLOT_H: f32 = 24.0;
/// Tile / X lockup edge.
const TILE: f32 = 24.0;
/// YouTube mark floor (ToS III.F.2a).
const YT_H: f32 = 20.0;
const YT_W: f32 = 28.6;
/// Mark crop inside the official artboard.
const YT_VIEW: &str = "102.6875 119.167969 396 277.402343";

#[derive(IntoElement)]
pub struct PlatformGlyph {
    id: ElementId,
    platform: ChatPlatform,
    appearance: Option<Appearance>,
}

impl PlatformGlyph {
    pub fn new(platform: ChatPlatform) -> Self {
        PlatformGlyph {
            id: ("platform-glyph", platform as usize).into(),
            platform,
            appearance: None,
        }
    }

    /// Override the stable element ID when repeating a platform under one parent.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

fn paint_mark(window: &mut Window, bounds: Bounds<gpui::Pixels>, image: Arc<RenderImage>) {
    let _ = window.paint_image(bounds, bounds, gpui::Corners::default(), image, 0, false);
}

fn brand_img(svg: &str, w: u32, h: u32, window: &mut Window) -> Option<Arc<RenderImage>> {
    chrome::rasterise_for_kit(svg, w, h, window)
}

fn youtube_svg() -> String {
    let raw = include_str!("../icons/youtube-icon-red.svg");
    // Crop clear space so the painted box is the visible mark.
    if let Some(rest) = raw
        .split_once("<svg")
        .and_then(|(_, rest)| rest.split_once('>').map(|(_, body)| body))
    {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{YT_VIEW}" width="{YT_W}" height="{YT_H}">{rest}"#
        )
    } else {
        raw.to_string()
    }
}

fn x_lockup_svg(dark: bool) -> &'static str {
    if dark {
        include_str!("../icons/x-logo-lockup-white-on-black.svg")
    } else {
        include_str!("../icons/x-logo-lockup-black-on-white.svg")
    }
}

/// Tile fill + ink for platforms that sit on a chip (not YouTube / X).
fn tile_colors(platform: ChatPlatform, t: &Theme) -> Option<(Color, Color)> {
    match platform {
        ChatPlatform::Twitch => Some((
            with_alpha(fixed::PLATFORM_TWITCH, 0.15),
            fixed::PLATFORM_TWITCH_INK,
        )),
        ChatPlatform::Kick => Some((fixed::PLATFORM_KICK, fixed::PLATFORM_KICK_INK)),
        ChatPlatform::Facebook => Some((
            with_alpha(fixed::PLATFORM_FACEBOOK, 0.15),
            fixed::PLATFORM_FACEBOOK,
        )),
        ChatPlatform::Instagram => Some((
            with_alpha(fixed::PLATFORM_INSTAGRAM, 0.15),
            fixed::PLATFORM_INSTAGRAM,
        )),
        ChatPlatform::Tiktok => Some((with_alpha(t.foreground, 0.1), t.foreground)),
        ChatPlatform::Custom => Some((with_alpha(t.foreground, 0.1), t.muted_foreground)),
        ChatPlatform::Youtube | ChatPlatform::X => None,
    }
}

impl RenderOnce for PlatformGlyph {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let label: SharedString = self.platform.label().into();
        let slot = div()
            .id(self.id)
            .flex()
            .flex_none()
            .w(px(SLOT_W))
            .h(px(SLOT_H))
            .items_center()
            .justify_center()
            .overflow_hidden()
            .role(gpui::Role::Image)
            .aria_label(label);

        match self.platform {
            ChatPlatform::Youtube => {
                let raster = brand_img(
                    &youtube_svg(),
                    (YT_W * 2.0) as u32,
                    (YT_H * 2.0) as u32,
                    window,
                );
                let mark = match raster {
                    Some(image) => div()
                        .w(px(YT_W))
                        .h(px(YT_H))
                        .flex_none()
                        // A canvas has no children: without a size it lays
                        // out at 0×0 and the mark paints nothing.
                        .child(
                            canvas(
                                move |_, _, _| (),
                                move |bounds, _, window, _| {
                                    paint_mark(window, bounds, image.clone());
                                },
                            )
                            .size_full(),
                        )
                        .into_any_element(),
                    None => icon(IconName::YoutubeLogo, YT_H, hsla(fixed::PLATFORM_YOUTUBE))
                        .into_any_element(),
                };
                slot.child(mark)
            }
            ChatPlatform::X => {
                let dark = is_dark(t);
                let raster = brand_img(x_lockup_svg(dark), 48, 48, window);
                let mark = match raster {
                    Some(image) => div()
                        .size(px(TILE))
                        .flex_none()
                        .overflow_hidden()
                        .rounded(px(radius::CHIP))
                        // A canvas has no children: without a size it lays
                        // out at 0×0 and the mark paints nothing.
                        .child(
                            canvas(
                                move |_, _, _| (),
                                move |bounds, _, window, _| {
                                    paint_mark(window, bounds, image.clone());
                                },
                            )
                            .size_full(),
                        )
                        .into_any_element(),
                    None => div()
                        .size(px(TILE))
                        .rounded(px(radius::CHIP))
                        .bg(hsla(if dark { 0x000000ff } else { 0xffffffff }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(
                            IconName::XLogo,
                            16.0,
                            hsla(if dark { 0xffffffff } else { 0x000000ff }),
                        ))
                        .into_any_element(),
                };
                slot.child(mark)
            }
            other => {
                let (fill, ink) = tile_colors(other, t).unwrap_or((t.muted, t.foreground));
                slot.child(
                    div()
                        .size(px(TILE))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(radius::CHIP))
                        .bg(hsla(fill))
                        .child(icon(other.icon(), 16.0, hsla(ink))),
                )
            }
        }
    }
}

/// A platform's bare mark at text size (`ChatPlatformIcon`: chat rows, the
/// community list, Sidekick's sources): YouTube's official red mark, never a
/// redrawn glyph, at least 20 px tall (YouTube's API terms, III.F.2a) with
/// its width from the mark's aspect; every other platform its glyph in the
/// brand tint. A surface without room for 20 px shows the word instead.
#[derive(IntoElement)]
pub struct PlatformMark {
    id: ElementId,
    platform: ChatPlatform,
    size: f32,
    appearance: Option<Appearance>,
}

impl PlatformMark {
    pub fn new(platform: ChatPlatform) -> Self {
        PlatformMark {
            id: ("platform-mark", platform as usize).into(),
            platform,
            size: 16.0,
            appearance: None,
        }
    }

    /// The mark's height (16 by default); YouTube's never goes under 20.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Override the stable element ID when repeating a platform under one parent.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for PlatformMark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let label: SharedString = self.platform.label().into();
        let mark = div()
            .id(self.id)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .role(gpui::Role::Image)
            .aria_label(label);
        if self.platform != ChatPlatform::Youtube {
            // Electron's ChatPlatformIcon draws every glyph at
            // `weight="fill"` (Twitch a solid purple tile).
            return mark.child(icon(
                self.platform.icon().filled(),
                self.size,
                self.platform.tint_hsla(t),
            ));
        }
        let h = self.size.max(YT_H);
        let w = (h * YT_W / YT_H * 100.0).round() / 100.0;
        let scale = window.scale_factor().max(1.0);
        let raster = brand_img(
            &youtube_svg(),
            (w * scale).ceil() as u32,
            (h * scale).ceil() as u32,
            window,
        );
        let mark = mark.w(px(w)).h(px(h));
        match raster {
            // A canvas has no size of its own: without `size_full` it lays
            // out at 0×0 and the mark paints nothing.
            Some(image) => mark.child(
                canvas(
                    move |_, _, _| (),
                    move |bounds, _, window, _| paint_mark(window, bounds, image.clone()),
                )
                .size_full(),
            ),
            None => mark.child(icon(
                IconName::YoutubeLogo,
                h,
                hsla(fixed::PLATFORM_YOUTUBE),
            )),
        }
    }
}

/// X's verification kinds (`verified_type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifiedKind {
    /// Premium / Premium+: the blue check.
    Blue,
    /// Verified Organizations: the gold check.
    Business,
    /// Government accounts: the grey check.
    Government,
}

impl VerifiedKind {
    /// What the check means, for its name and hover hint (`X_VERIFIED_LABEL`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Blue => "Verified on X",
            Self::Business => "Verified organization on X",
            Self::Government => "Government account on X",
        }
    }

    /// X's own badge, unchanged (brand rules: never a redrawn glyph).
    fn svg(self) -> &'static str {
        match self {
            Self::Blue => include_str!("../icons/x-verified-premium-blue.svg"),
            Self::Business => include_str!("../icons/x-verified-business-gold.svg"),
            Self::Government => include_str!("../icons/x-verified-government-gray.svg"),
        }
    }
}

/// X's verified check after an author's name (Electron's `VerifiedCheck`,
/// comment-row.tsx): X's own badge at 16 px, named for what it means, with
/// that as its hover hint. Rasterised once per size and scale, like the
/// other brand marks.
#[derive(IntoElement)]
pub struct VerifiedCheck {
    id: ElementId,
    kind: VerifiedKind,
    size: f32,
}

impl VerifiedCheck {
    pub fn new(id: impl Into<ElementId>, kind: VerifiedKind) -> Self {
        VerifiedCheck {
            id: id.into(),
            kind,
            size: 16.0,
        }
    }

    /// The badge's side in px (16, `size-4`, by default).
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for VerifiedCheck {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let label = self.kind.label();
        let side = (self.size * window.scale_factor().max(1.0)).ceil() as u32;
        let mark = div()
            .id(self.id)
            .flex_none()
            .size(px(self.size))
            .role(gpui::Role::Image)
            .aria_label(label)
            .tooltip(crate::tooltip::tooltip(label));
        match brand_img(self.kind.svg(), side, side, window) {
            // A canvas lays out at 0×0 without `size_full`.
            Some(image) => mark.child(
                canvas(
                    move |_, _, _| (),
                    move |bounds, _, window, _| paint_mark(window, bounds, image.clone()),
                )
                .size_full(),
            ),
            None => {
                let t = resolve(None, window, cx);
                mark.child(icon(
                    IconName::SealCheckFill,
                    self.size,
                    hsla(t.muted_foreground),
                ))
            }
        }
    }
}
