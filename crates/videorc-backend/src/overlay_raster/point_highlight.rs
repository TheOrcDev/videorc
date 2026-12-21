//! Plan 274 S3: the Point highlight. Everything outside a soft rounded box
//! dims by 40 %. The box is one small bitmap (the hole with its soft edge,
//! dim at its border); the compositor dims the rest of the canvas with four
//! plain bands around it, so nothing canvas-sized is ever rasterised and
//! the box can move with Focus zoom for free.

use super::OverlayImage;

/// How dark the rest of the picture goes: 40 % black.
pub(crate) const DIM_ALPHA: u8 = 102;

/// The highlight's measures on a canvas, in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PointHighlightSize {
    /// The bitmap: the box plus its soft edge on every side.
    pub width: u32,
    pub height: u32,
    /// The clear box itself.
    pub hole_width: f32,
    pub hole_height: f32,
    pub radius: f32,
    /// How wide the edge from clear to dim is.
    pub feather: f32,
}

/// The box for a `width` × `height` canvas: sized by the shorter side, as
/// the ring is, so the vertical leg's box is the landscape one's size.
/// About a button or a line or two of text at 1080p.
pub(crate) fn point_highlight_size(width: u32, height: u32) -> PointHighlightSize {
    let scale = (f64::from(width.min(height).max(1)) / 1080.0).clamp(0.25, 4.0) as f32;
    sized_hole(scale, 360.0 * scale, 200.0 * scale, 28.0 * scale)
}

/// Plan 274 S4: the box around a named thing ("the Save button"): the
/// found words, already padded, `hole_width` × `hole_height` canvas pixels,
/// with the same soft edge.
pub(crate) fn point_highlight_box_size(
    canvas_width: u32,
    canvas_height: u32,
    hole_width: u32,
    hole_height: u32,
) -> PointHighlightSize {
    let scale =
        (f64::from(canvas_width.min(canvas_height).max(1)) / 1080.0).clamp(0.25, 4.0) as f32;
    let (hole_width, hole_height) = (hole_width.max(1) as f32, hole_height.max(1) as f32);
    sized_hole(scale, hole_width, hole_height, 14.0 * scale)
}

fn sized_hole(scale: f32, hole_width: f32, hole_height: f32, radius: f32) -> PointHighlightSize {
    let feather = (18.0 * scale).max(2.0);
    let even = |value: f32| {
        let value = value.ceil() as u32;
        value + value % 2
    };
    PointHighlightSize {
        width: even(hole_width + feather * 2.0),
        height: even(hole_height + feather * 2.0),
        hole_width,
        hole_height,
        radius,
        feather,
    }
}

/// How far `(x, y)` is outside a rounded box centred at the origin, in
/// pixels (negative inside).
fn rounded_box_distance(x: f32, y: f32, half_width: f32, half_height: f32, radius: f32) -> f32 {
    let radius = radius.min(half_width).min(half_height);
    let qx = x.abs() - (half_width - radius);
    let qy = y.abs() - (half_height - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The box as straight-alpha RGBA (black, so the same bytes in BGRA): clear
/// in the middle, 40 % black at its border, matching the bands around it.
pub(crate) fn point_highlight(width: u32, height: u32) -> Option<OverlayImage> {
    render_hole(point_highlight_size(width, height))
}

/// Plan 274 S4: the box around a named thing, as [`point_highlight`] draws
/// its fixed one.
pub(crate) fn point_highlight_box(
    canvas_width: u32,
    canvas_height: u32,
    hole_width: u32,
    hole_height: u32,
) -> Option<OverlayImage> {
    render_hole(point_highlight_box_size(
        canvas_width,
        canvas_height,
        hole_width,
        hole_height,
    ))
}

fn render_hole(size: PointHighlightSize) -> Option<OverlayImage> {
    if size.width == 0 || size.height == 0 {
        return None;
    }
    let (centre_x, centre_y) = (size.width as f32 / 2.0, size.height as f32 / 2.0);
    let (half_width, half_height) = (size.hole_width / 2.0, size.hole_height / 2.0);
    let mut rgba = vec![0_u8; size.width as usize * size.height as usize * 4];
    for (index, pixel) in rgba.chunks_exact_mut(4).enumerate() {
        let x = (index % size.width as usize) as f32 + 0.5 - centre_x;
        let y = (index / size.width as usize) as f32 + 0.5 - centre_y;
        let distance = rounded_box_distance(x, y, half_width, half_height, size.radius);
        let dim = smoothstep(-size.feather / 2.0, size.feather / 2.0, distance);
        pixel[3] = (f32::from(DIM_ALPHA) * dim).round() as u8;
    }
    Some(OverlayImage {
        width: size.width,
        height: size.height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(image: &OverlayImage, x: u32, y: u32) -> u8 {
        image.rgba[((y * image.width + x) * 4 + 3) as usize]
    }

    /// The highlight's golden: its size at 1080p, the vertical leg and 4K,
    /// and the pixels that make it a soft clear box in a dim border.
    #[test]
    fn the_highlight_golden() {
        let size = point_highlight_size(1920, 1080);
        assert_eq!((size.width, size.height), (396, 236));
        assert_eq!(point_highlight_size(1080, 1920), size);
        assert_eq!(point_highlight_size(3840, 2160).width, 792);
        let image = point_highlight(1920, 1080).expect("highlight");
        assert_eq!((image.width, image.height), (396, 236));
        // Black everywhere: only the alpha changes.
        assert!(image.rgba.chunks_exact(4).all(|p| p[..3] == [0, 0, 0]));
        let (cx, cy) = (198, 118);
        // The box is clear, to near its edge.
        assert_eq!(alpha(&image, cx, cy), 0);
        assert_eq!(alpha(&image, cx + 160, cy), 0);
        assert_eq!(alpha(&image, cx, cy + 85), 0);
        // The border matches the bands: exactly 40 % black.
        for (x, y) in [(0, 0), (395, 0), (0, 235), (395, 235), (0, cy), (cx, 0)] {
            assert_eq!(alpha(&image, x, y), DIM_ALPHA, "({x},{y})");
        }
        // The edge is soft: half way at the box's own edge.
        let edge = alpha(&image, cx + 180, cy);
        assert!((40..=62).contains(&edge), "{edge}");
        // The corner is rounded: dimmer at the corner than along a side.
        assert!(alpha(&image, cx + 175, cy + 95) > alpha(&image, cx + 175, cy));
    }

    /// Plan 274 S4: the box around a named thing is its size, with the same
    /// soft edge and dim border.
    #[test]
    fn a_named_box_is_its_own_size() {
        let size = point_highlight_box_size(1920, 1080, 240, 50);
        assert_eq!((size.hole_width, size.hole_height), (240.0, 50.0));
        assert_eq!((size.width, size.height), (276, 86));
        let image = point_highlight_box(1920, 1080, 240, 50).expect("box");
        let (cx, cy) = (138, 43);
        assert_eq!(alpha(&image, cx, cy), 0);
        assert_eq!(alpha(&image, cx + 100, cy), 0);
        assert_eq!(alpha(&image, 0, 0), DIM_ALPHA);
        assert_eq!(alpha(&image, cx, 0), DIM_ALPHA);
    }
}
