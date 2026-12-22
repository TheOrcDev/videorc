//! Plan 274 S1: the Point ring. A soft ring with an outer glow, in the
//! accent colour with a dark outline so it reads on a white editor and a
//! black terminal alike; 4 px wide at 1080p. Drawn once per canvas size and
//! cached by the compositor; the fade rides the draw's opacity.

use tiny_skia::Pixmap;

use super::OverlayImage;
use super::canvas::{Rgba, Shadow, StrokeStyle, circle, round_rect, stroke_path, with_shadow};

/// The ring's colour. The backend has no theme, so the ring keeps one
/// bright accent and relies on its dark outline for contrast.
pub(crate) const RING_ACCENT: Rgba = Rgba::hex(0xFFC83D);
const RING_OUTLINE: Rgba = Rgba::new(12, 12, 16, 0.85);
const RING_GLOW: Rgba = Rgba::new(255, 200, 61, 0.6);

/// The ring's measures on a canvas, in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PointRingSize {
    /// The square bitmap's side.
    pub side: u32,
    /// The ring's radius, to the middle of its stroke.
    pub radius: f32,
    pub stroke: f32,
    pub outline: f32,
    pub glow: f32,
}

/// The ring for a `width` × `height` canvas: sized by the shorter side, so
/// the vertical leg's ring is the landscape one's size.
pub(crate) fn point_ring_size(width: u32, height: u32) -> PointRingSize {
    let scale = (f64::from(width.min(height).max(1)) / 1080.0).clamp(0.25, 4.0) as f32;
    let radius = 52.0 * scale;
    let stroke = (4.0 * scale).max(2.0);
    let outline = (1.5 * scale).max(1.0);
    let glow = 12.0 * scale;
    let reach = radius + stroke / 2.0 + outline + glow * 1.5;
    let side = (reach * 2.0).ceil() as u32;
    PointRingSize {
        side: side + side % 2,
        radius,
        stroke,
        outline,
        glow,
    }
}

/// The ring as straight-alpha RGBA, centred in a square bitmap.
pub(crate) fn point_ring(width: u32, height: u32) -> Option<OverlayImage> {
    let size = point_ring_size(width, height);
    let mut pixmap = Pixmap::new(size.side, size.side)?;
    let centre = size.side as f32 / 2.0;
    let path = circle(centre, centre, size.radius)?;
    // The dark outline, a little wider than the accent, carries the glow.
    with_shadow(
        &mut pixmap,
        Some(Shadow {
            color: RING_GLOW,
            blur: size.glow,
            offset_x: 0.0,
            offset_y: 0.0,
        }),
        |target, dx, dy| {
            stroke_path(
                target,
                &path,
                StrokeStyle::new(RING_OUTLINE, size.stroke + size.outline * 2.0),
                dx,
                dy,
            );
        },
    );
    stroke_path(
        &mut pixmap,
        &path,
        StrokeStyle::new(RING_ACCENT, size.stroke),
        0.0,
        0.0,
    );
    Some(OverlayImage::from_pixmap(pixmap))
}

/// Plan 274 S4: the ring around a named thing ("the Save button"): the same
/// stroke, outline and glow, as a rounded box around `box_width` ×
/// `box_height` canvas pixels (the found words, already padded).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PointBoxRingSize {
    /// The bitmap: the box plus the stroke's reach on every side.
    pub width: u32,
    pub height: u32,
    /// The box, to the middle of its stroke.
    pub box_width: f32,
    pub box_height: f32,
    pub radius: f32,
    pub stroke: f32,
    pub outline: f32,
    pub glow: f32,
}

pub(crate) fn point_box_ring_size(
    canvas_width: u32,
    canvas_height: u32,
    box_width: u32,
    box_height: u32,
) -> PointBoxRingSize {
    let ring = point_ring_size(canvas_width, canvas_height);
    let scale = ring.stroke / 4.0;
    let (box_width, box_height) = (box_width.max(1) as f32, box_height.max(1) as f32);
    let reach = ring.stroke / 2.0 + ring.outline + ring.glow * 1.5;
    let even = |value: f32| {
        let value = value.ceil() as u32;
        value + value % 2
    };
    PointBoxRingSize {
        width: even(box_width + reach * 2.0),
        height: even(box_height + reach * 2.0),
        box_width,
        box_height,
        radius: (14.0 * scale).min(box_width.min(box_height) / 2.0),
        stroke: ring.stroke,
        outline: ring.outline,
        glow: ring.glow,
    }
}

/// The box ring as straight-alpha RGBA, centred in its bitmap.
pub(crate) fn point_box_ring(
    canvas_width: u32,
    canvas_height: u32,
    box_width: u32,
    box_height: u32,
) -> Option<OverlayImage> {
    let size = point_box_ring_size(canvas_width, canvas_height, box_width, box_height);
    let mut pixmap = Pixmap::new(size.width, size.height)?;
    let x = (size.width as f32 - size.box_width) / 2.0;
    let y = (size.height as f32 - size.box_height) / 2.0;
    let path = round_rect(x, y, size.box_width, size.box_height, size.radius)?;
    with_shadow(
        &mut pixmap,
        Some(Shadow {
            color: RING_GLOW,
            blur: size.glow,
            offset_x: 0.0,
            offset_y: 0.0,
        }),
        |target, dx, dy| {
            stroke_path(
                target,
                &path,
                StrokeStyle::new(RING_OUTLINE, size.stroke + size.outline * 2.0),
                dx,
                dy,
            );
        },
    );
    stroke_path(
        &mut pixmap,
        &path,
        StrokeStyle::new(RING_ACCENT, size.stroke),
        0.0,
        0.0,
    );
    Some(OverlayImage::from_pixmap(pixmap))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The box ring's golden: the ring's stroke around a padded word, its
    /// middle clear (it never covers what it names), its corners clear.
    #[test]
    fn the_box_ring_golden() {
        let size = point_box_ring_size(1920, 1080, 200, 60);
        assert_eq!(size.stroke, 4.0);
        assert_eq!(size.radius, 14.0);
        let ring = point_box_ring(1920, 1080, 200, 60).expect("box ring");
        assert_eq!((ring.width, ring.height), (size.width, size.height));
        let (cx, cy) = (ring.width / 2, ring.height / 2);
        assert_eq!(pixel(&ring, cx, cy)[3], 0, "the words stay clear");
        // On the stroke: the accent, on the top edge and the right edge.
        let top = (ring.height - 60) / 2;
        let right = (ring.width + 200) / 2;
        for (x, y) in [(cx, top), (right, cy)] {
            let [r, g, b, a] = pixel(&ring, x, y);
            assert_eq!(a, 255, "({x},{y})");
            assert!(r >= 250 && (190..=210).contains(&g) && b <= 80);
        }
        assert_eq!(pixel(&ring, 0, 0)[3], 0);
        // A 4K canvas draws it twice as thick.
        assert_eq!(point_box_ring_size(3840, 2160, 400, 120).stroke, 8.0);
        // A thin box never gets a radius past its half.
        assert_eq!(point_box_ring_size(1920, 1080, 300, 10).radius, 5.0);
    }

    fn pixel(image: &OverlayImage, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * image.width + x) * 4) as usize;
        image.rgba[at..at + 4].try_into().unwrap()
    }

    /// The ring's golden: its size at 1080p and at 4K, and the pixels that
    /// make it a ring (clear middle, accent stroke, dark outline, a glow
    /// that fades to nothing at the corners). Sampled rather than hashed so
    /// tiny-skia's float rounding on another CPU cannot fail it.
    #[test]
    fn the_ring_golden() {
        let size = point_ring_size(1920, 1080);
        assert_eq!(size.radius, 52.0);
        assert_eq!(size.stroke, 4.0);
        assert_eq!(size.side, 148);
        // The vertical leg draws the same ring.
        assert_eq!(point_ring_size(1080, 1920), size);
        assert_eq!(point_ring_size(3840, 2160).side, 294);
        let ring = point_ring(1920, 1080).expect("ring");
        assert_eq!((ring.width, ring.height), (148, 148));
        let centre = 74;
        // The middle is clear: the ring never covers what it points at.
        assert_eq!(pixel(&ring, centre, centre)[3], 0);
        assert_eq!(pixel(&ring, centre + 30, centre)[3], 0);
        // On the stroke: the accent, opaque, on all four sides.
        for (x, y) in [
            (centre + 52, centre),
            (centre - 52, centre),
            (centre, centre + 52),
            (centre, centre - 52),
        ] {
            let [r, g, b, a] = pixel(&ring, x, y);
            assert_eq!(a, 255, "({x},{y})");
            assert!(
                r >= 250 && (190..=210).contains(&g) && b <= 80,
                "{r},{g},{b}"
            );
        }
        // Just outside the stroke: the dark outline.
        let [r, g, b, a] = pixel(&ring, centre + 54, centre);
        assert!(a > 150 && r < 80 && g < 80 && b < 80, "{r},{g},{b},{a}");
        // Beyond it: the glow, warm and fading.
        let glow = pixel(&ring, centre + 62, centre);
        assert!(glow[3] > 10 && glow[3] < 200, "{glow:?}");
        assert!(glow[0] > glow[2], "warm: {glow:?}");
        // The corners are clear.
        assert_eq!(pixel(&ring, 0, 0)[3], 0);
        assert_eq!(pixel(&ring, 147, 147)[3], 0);
    }
}
