//! The light's GPUI view on Linux: one per light window.
//!
//! - **The whole band** (Wayland, and X11 with a compositor): one window over
//!   the whole monitor, clear in the middle. Each lit edge is a quad with a
//!   linear gradient (full colour at the screen edge, clear over the inner
//!   40 %), and each lit corner a small picture drawn here once per look (a
//!   radial fade GPUI has no gradient for), so the band is the model's
//!   [`band_layout`] exactly.
//! - **A strip** (X11 without a compositor): the window is the strip itself,
//!   one solid colour. Without a compositor nothing is blended, so there is
//!   no fade and no rounded corner (plan 263, "X11").
//!
//! The view draws only when its look or its size changes, or while a 100 ms
//! fade runs; it never draws per frame otherwise.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    Bounds, Context, Hsla, IntoElement, ParentElement, Pixels, Render, RenderImage, Styled, Window,
    canvas, div, fill, linear_color_stop, linear_gradient, point, px, size,
};
use videorc_app_core::ring_light::geometry::FADE_START;
use videorc_app_core::ring_light::{
    BandLayout, Corner, CornerPiece, Edge, FADE, Look, band_layout,
};

/// Which part of the light a window draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The whole band over the whole monitor.
    Whole,
    /// One opaque strip (X11 without a compositor).
    Strip(Edge),
}

impl Part {
    pub fn id(self) -> &'static str {
        match self {
            Part::Whole => "whole",
            Part::Strip(edge) => edge.id(),
        }
    }
}

/// What the view last drew, for `ring-light-state` (the presenter has no
/// GPUI context when it answers).
#[derive(Debug, Clone, Default)]
pub struct ViewReport {
    /// The window's size as GPUI laid it out, in logical pixels: on Wayland
    /// the size the compositor's last layer-surface `configure` gave.
    pub viewport: Option<(f32, f32)>,
    pub scale: Option<f32>,
    /// The light's opacity in the last frame (0 while invisible or armed).
    pub opacity: f32,
    pub frames: u64,
    /// The band's width in device pixels in the last frame.
    pub band_pixels: Option<u32>,
    pub corners: usize,
}

pub type SharedReport = Rc<RefCell<ViewReport>>;

/// The 100 ms fade between two opacities.
#[derive(Debug, Clone, Copy)]
struct Fade {
    from: f32,
    to: f32,
    started: Instant,
}

impl Fade {
    fn at(self, now: Instant) -> (f32, bool) {
        let t = now.saturating_duration_since(self.started).as_secs_f32() / FADE.as_secs_f32();
        if t >= 1.0 {
            (self.to, true)
        } else {
            (self.from + (self.to - self.from) * t.max(0.0), false)
        }
    }
}

/// A lit corner's picture, cached per look and band.
struct CornerImage {
    corner: Corner,
    key: (u32, [u32; 3], u32),
    image: Arc<RenderImage>,
}

pub struct LightView {
    part: Part,
    look: Look,
    lit: bool,
    fade: Fade,
    corners: Vec<CornerImage>,
    /// Pictures replaced since the last frame, dropped from the atlas there.
    stale: Vec<Arc<RenderImage>>,
    report: SharedReport,
}

impl LightView {
    pub fn new(part: Part, look: Look, lit: bool, report: SharedReport) -> Self {
        let opacity = if lit { 1.0 } else { 0.0 };
        Self {
            part,
            look,
            lit,
            // A light that opens lit fades in from clear.
            fade: Fade {
                from: 0.0,
                to: opacity,
                started: Instant::now(),
            },
            corners: Vec::new(),
            stale: Vec::new(),
            report,
        }
    }

    /// A new look (applied at once) and lit state (faded).
    pub fn set(&mut self, look: Look, lit: bool, cx: &mut Context<Self>) {
        let now = Instant::now();
        if lit != self.lit {
            let (current, _) = self.fade.at(now);
            self.fade = Fade {
                from: current,
                to: if lit { 1.0 } else { 0.0 },
                started: now,
            };
            self.lit = lit;
            cx.notify();
        }
        if look != self.look {
            self.look = look;
            cx.notify();
        }
    }

    /// The corner pictures for `layout`, drawn again only when the look or
    /// the band changed.
    fn corner_images(
        &mut self,
        layout: &BandLayout,
        scale: f32,
    ) -> Vec<(CornerPiece, Arc<RenderImage>)> {
        let key = |piece: &CornerPiece| {
            (
                (piece.rect.width * f64::from(scale)).round() as u32,
                self.look.rgb.map(f32::to_bits),
                self.look.brightness.to_bits(),
            )
        };
        let mut out = Vec::new();
        let mut kept = Vec::new();
        for piece in &layout.corners {
            let piece_key = key(piece);
            let image = match self
                .corners
                .iter()
                .position(|cached| cached.corner == piece.corner && cached.key == piece_key)
            {
                Some(index) => self.corners.swap_remove(index).image,
                None => Arc::new(corner_picture(piece, scale, &self.look)),
            };
            kept.push(CornerImage {
                corner: piece.corner,
                key: piece_key,
                image: image.clone(),
            });
            out.push((*piece, image));
        }
        self.stale
            .extend(self.corners.drain(..).map(|cached| cached.image));
        self.corners = kept;
        out
    }
}

/// sRGB channels and an alpha (0 to 1) as `0xRRGGBBAA`, the form the kit
/// paints a colour from (`hsla(token)`). The light's colour is the warmth's,
/// never a theme token, so it is packed here rather than named.
fn packed(rgb: [f32; 3], alpha: f32) -> u32 {
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(rgb[0]) << 24) | (byte(rgb[1]) << 16) | (byte(rgb[2]) << 8) | byte(alpha)
}

/// The colour at full strength with `alpha`.
fn colour(look: &Look, alpha: f32) -> Hsla {
    videorc_kit::theme::hsla(packed(look.rgb, alpha))
}

/// The gradient's direction for an edge: from the screen edge inwards
/// (0 is towards the top, clockwise).
fn inward_angle(edge: Edge) -> f32 {
    match edge {
        Edge::Top => 180.0,
        Edge::Right => 270.0,
        Edge::Bottom => 0.0,
        Edge::Left => 90.0,
    }
}

/// The alpha at `distance` from a corner piece's arc centre: clear inside
/// the band's inner edge, full from where the strips' fade starts, linear
/// between, as the strips' gradient is.
pub fn corner_alpha(piece: &CornerPiece, distance: f64) -> f64 {
    let span = piece.solid_radius - piece.clear_radius;
    if span <= 0.0 {
        return if distance > piece.clear_radius {
            1.0
        } else {
            0.0
        };
    }
    ((distance - piece.clear_radius) / span).clamp(0.0, 1.0)
}

/// One corner's picture in device pixels, BGRA with straight alpha (GPUI's
/// `RenderImage`), the look's colour at its brightness.
fn corner_picture(piece: &CornerPiece, scale: f32, look: &Look) -> RenderImage {
    let scale = f64::from(scale);
    let side = (piece.rect.width * scale).round().max(1.0) as u32;
    let rgb = look
        .rgb
        .map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
    let brightness = f64::from(look.brightness.clamp(0.0, 1.0));
    let mut pixels = image::RgbaImage::new(side, side);
    for (x, y, pixel) in pixels.enumerate_pixels_mut() {
        // The pixel's centre in screen points.
        let px_x = piece.rect.x + (f64::from(x) + 0.5) / scale;
        let px_y = piece.rect.y + (f64::from(y) + 0.5) / scale;
        let distance = ((px_x - piece.center.0).powi(2) + (px_y - piece.center.1).powi(2)).sqrt();
        let alpha = (corner_alpha(piece, distance) * brightness * 255.0).round() as u8;
        // BGRA.
        *pixel = image::Rgba([rgb[2], rgb[1], rgb[0], alpha]);
    }
    RenderImage::new(vec![image::Frame::new(pixels)])
}

impl Render for LightView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.stale.drain(..) {
            let _ = window.drop_image(image);
        }
        let now = Instant::now();
        let (opacity, settled) = self.fade.at(now);
        if !settled {
            window.request_animation_frame();
        }
        let viewport = window.viewport_size();
        let scale = window.scale_factor();
        let look = self.look;
        let part = self.part;

        let (layout, corners) = if part == Part::Whole {
            let layout = band_layout(
                (f64::from(viewport.width), f64::from(viewport.height)),
                f64::from(scale),
                look.width,
                look.edges,
            );
            let corners = self.corner_images(&layout, scale);
            (Some(layout), corners)
        } else {
            (None, Vec::new())
        };

        {
            let mut report = self.report.borrow_mut();
            report.viewport = Some((f32::from(viewport.width), f32::from(viewport.height)));
            report.scale = Some(scale);
            report.opacity = opacity;
            report.frames += 1;
            report.band_pixels = layout.as_ref().map(|layout| layout.band_pixels);
            report.corners = corners.len();
        }
        let _ = cx;

        // The whole band fades as one element; a strip (no compositor, so
        // no blending) darkens its colour instead.
        let element_opacity = if part == Part::Whole { opacity } else { 1.0 };
        div().size_full().opacity(element_opacity).child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    paint(
                        bounds,
                        part,
                        &look,
                        opacity,
                        layout.as_ref(),
                        &corners,
                        window,
                    );
                },
            )
            .size_full(),
        )
    }
}

fn paint(
    bounds: Bounds<Pixels>,
    part: Part,
    look: &Look,
    opacity: f32,
    layout: Option<&BandLayout>,
    corners: &[(CornerPiece, Arc<RenderImage>)],
    window: &mut Window,
) {
    if look.brightness * opacity <= 0.0 {
        // Clear: arming, the invisible smoke presentation, or faded out.
        return;
    }
    match part {
        Part::Strip(_) => {
            // No compositor: nothing is blended, so the strip is the colour
            // at its brightness over black, opaque.
            let rgb = look.rgb.map(|channel| channel * look.brightness * opacity);
            window.paint_quad(fill(bounds, videorc_kit::theme::hsla(packed(rgb, 1.0))));
        }
        Part::Whole => {
            let Some(layout) = layout else {
                return;
            };
            let at = |x: f64, y: f64, width: f64, height: f64| {
                Bounds::new(
                    point(
                        bounds.origin.x + px(x as f32),
                        bounds.origin.y + px(y as f32),
                    ),
                    size(px(width as f32), px(height as f32)),
                )
            };
            // The element's opacity carries the fade.
            let full = colour(look, look.brightness);
            let clear = colour(look, 0.0);
            for strip in &layout.edges {
                let rect = strip.rect;
                window.paint_quad(fill(
                    at(rect.x, rect.y, rect.width, rect.height),
                    linear_gradient(
                        inward_angle(strip.edge),
                        linear_color_stop(full, FADE_START as f32),
                        linear_color_stop(clear, 1.0),
                    ),
                ));
            }
            for (piece, image) in corners {
                let rect = piece.rect;
                let target = at(rect.x, rect.y, rect.width, rect.height);
                // The picture carries the brightness.
                let _ =
                    window.paint_image(target, target, Default::default(), image.clone(), 0, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::ring_light::Edges;

    #[test]
    fn a_corner_is_clear_inside_the_band_and_full_where_the_strips_are() {
        let layout = band_layout((1000.0, 500.0), 1.0, 0.1, Edges::ALL);
        let piece = layout.corners[0];
        // Band 50: clear at one band from the centre, full from 1.4 bands.
        assert_eq!(corner_alpha(&piece, 40.0), 0.0);
        assert_eq!(corner_alpha(&piece, piece.clear_radius), 0.0);
        assert_eq!(corner_alpha(&piece, piece.solid_radius), 1.0);
        assert_eq!(corner_alpha(&piece, 100.0), 1.0);
        let middle = (piece.clear_radius + piece.solid_radius) / 2.0;
        assert!((corner_alpha(&piece, middle) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_corner_picture_is_opaque_at_the_screen_corner_and_clear_at_the_arc_centre() {
        let layout = band_layout((1000.0, 500.0), 2.0, 0.1, Edges::ALL);
        let look = Look {
            rgb: [1.0, 0.5, 0.25],
            brightness: 0.8,
            width: 0.1,
            edges: Edges::ALL,
            boost: false,
        };
        let top_left = layout
            .corners
            .iter()
            .find(|piece| piece.corner == Corner::TopLeft)
            .unwrap();
        let picture = corner_picture(top_left, 2.0, &look);
        let side = picture.size(0).width.0 as u32;
        assert_eq!(side, (top_left.rect.width * 2.0).round() as u32);
        let bytes = picture.as_bytes(0).unwrap();
        let pixel = |x: u32, y: u32| {
            let at = ((y * side + x) * 4) as usize;
            [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
        };
        // BGRA, the colour at 80 %.
        assert_eq!(pixel(0, 0), [64, 128, 255, 204]);
        assert_eq!(pixel(side - 1, side - 1)[3], 0);
    }

    #[test]
    fn each_edge_fades_inwards() {
        assert_eq!(inward_angle(Edge::Top), 180.0);
        assert_eq!(inward_angle(Edge::Bottom), 0.0);
        assert_eq!(inward_angle(Edge::Left), 90.0);
        assert_eq!(inward_angle(Edge::Right), 270.0);
    }
}
