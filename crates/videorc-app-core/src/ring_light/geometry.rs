//! The band's shape on one screen, in points with the screen's top-left at
//! the origin.
//!
//! Each lit edge is a straight strip, full colour at the screen edge and
//! fading to clear over the inner 40 % of the band. Where two lit edges meet,
//! a corner piece (a square twice the band wide) rounds the inside corner
//! with a radius of one band: a radial fade around the arc's centre that
//! matches the strips at its sides. An edge whose neighbour is off runs to
//! the screen corner. The band is snapped to the screen's pixel grid, so it
//! is the same whole number of pixels on every edge.
//!
//! [`strips`] is the plain variant (X11 without a compositor, plan 263 R6):
//! opaque bars, no fade, no rounded corners.

use super::settings::Edges;

/// Where the fade starts, as a share of the band from the screen edge.
pub const FADE_START: f64 = 0.60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Left,
    Right,
    Bottom,
}

impl Edge {
    /// The popover's order.
    pub const ALL: [Edge; 4] = [Edge::Top, Edge::Left, Edge::Right, Edge::Bottom];

    /// The stored word.
    pub fn id(self) -> &'static str {
        match self {
            Edge::Top => "top",
            Edge::Left => "left",
            Edge::Right => "right",
            Edge::Bottom => "bottom",
        }
    }

    pub fn from_id(id: &str) -> Option<Edge> {
        Edge::ALL.into_iter().find(|edge| edge.id() == id)
    }

    /// The popover's label.
    pub fn label(self) -> &'static str {
        match self {
            Edge::Top => "Top",
            Edge::Left => "Left",
            Edge::Right => "Right",
            Edge::Bottom => "Bottom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::BottomRight,
    ];

    /// The two edges that meet here.
    pub fn edges(self) -> (Edge, Edge) {
        match self {
            Corner::TopLeft => (Edge::Top, Edge::Left),
            Corner::TopRight => (Edge::Top, Edge::Right),
            Corner::BottomLeft => (Edge::Bottom, Edge::Left),
            Corner::BottomRight => (Edge::Bottom, Edge::Right),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// One straight strip. Its fade runs away from `edge` (full colour on the
/// screen-edge side).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeRect {
    pub edge: Edge,
    pub rect: Rect,
}

/// One rounded inside corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CornerPiece {
    pub corner: Corner,
    /// The square the piece fills, two bands a side, at the screen corner.
    pub rect: Rect,
    /// The arc's centre, in screen points.
    pub center: (f64, f64),
    /// Clear at and inside this distance from the centre (the band's inner
    /// edge: one band).
    pub clear_radius: f64,
    /// Full colour from this distance out (where the strips' fade starts).
    pub solid_radius: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BandLayout {
    /// The band's width in points, snapped to whole pixels.
    pub band: f64,
    /// The band's width in pixels.
    pub band_pixels: u32,
    pub edges: Vec<EdgeRect>,
    pub corners: Vec<CornerPiece>,
}

/// The band in whole pixels for a short side of `short` pixels: `width` of
/// it, at least one pixel, and at most a quarter of it, so the two bands
/// and two rounded corners across the short side never overlap (at the
/// widest, 25 %, rounding up on a 2234 px side would otherwise ask for
/// 4 x 559 = 2236 px; Neon review of #3133).
pub fn band_pixels(short: f64, width: f32) -> u32 {
    let short = if short.is_finite() {
        short.max(0.0)
    } else {
        0.0
    };
    let width = if width.is_finite() {
        f64::from(width).max(0.0)
    } else {
        0.0
    };
    let most = (short / 4.0).floor().max(1.0);
    (short * width).round().clamp(1.0, most) as u32
}

/// The band in points: [`band_pixels`] of the short side at `scale`,
/// snapped to the pixel grid.
fn band_points(size: (f64, f64), scale: f64, width: f32) -> (f64, u32) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let short = size.0.min(size.1).max(0.0);
    let pixels = band_pixels(short * scale, width);
    (f64::from(pixels) / scale, pixels)
}

/// Whether a piece covers any area (a strip squeezed out between two
/// rounded corners at the widest band covers none, and is left out).
fn has_area(rect: &Rect) -> bool {
    rect.width > 0.0 && rect.height > 0.0
}

/// The layout for a screen of `size` points at `scale`, a band `width` of
/// the short side, and the lit `edges`.
pub fn band_layout(size: (f64, f64), scale: f64, width: f32, edges: Edges) -> BandLayout {
    let (w, h) = size;
    let (band, band_pixels) = band_points(size, scale, width);
    let corner_side = 2.0 * band;
    let corner_lit = |corner: Corner| {
        let (a, b) = corner.edges();
        edges.has(a) && edges.has(b)
    };

    let mut rects = Vec::new();
    for edge in Edge::ALL.into_iter().filter(|edge| edges.has(*edge)) {
        let rect = match edge {
            Edge::Top | Edge::Bottom => {
                let (start_corner, end_corner) = if edge == Edge::Top {
                    (Corner::TopLeft, Corner::TopRight)
                } else {
                    (Corner::BottomLeft, Corner::BottomRight)
                };
                let start = if corner_lit(start_corner) {
                    corner_side
                } else {
                    0.0
                };
                let end = if corner_lit(end_corner) {
                    w - corner_side
                } else {
                    w
                };
                let y = if edge == Edge::Top { 0.0 } else { h - band };
                Rect::new(start, y, end - start, band)
            }
            Edge::Left | Edge::Right => {
                let (start_corner, end_corner) = if edge == Edge::Left {
                    (Corner::TopLeft, Corner::BottomLeft)
                } else {
                    (Corner::TopRight, Corner::BottomRight)
                };
                let start = if corner_lit(start_corner) {
                    corner_side
                } else {
                    0.0
                };
                let end = if corner_lit(end_corner) {
                    h - corner_side
                } else {
                    h
                };
                let x = if edge == Edge::Left { 0.0 } else { w - band };
                Rect::new(x, start, band, end - start)
            }
        };
        if has_area(&rect) {
            rects.push(EdgeRect { edge, rect });
        }
    }

    let corners = Corner::ALL
        .into_iter()
        .filter(|corner| corner_lit(*corner))
        .map(|corner| {
            let (x, y) = match corner {
                Corner::TopLeft => (0.0, 0.0),
                Corner::TopRight => (w - corner_side, 0.0),
                Corner::BottomLeft => (0.0, h - corner_side),
                Corner::BottomRight => (w - corner_side, h - corner_side),
            };
            let center = match corner {
                Corner::TopLeft => (corner_side, corner_side),
                Corner::TopRight => (w - corner_side, corner_side),
                Corner::BottomLeft => (corner_side, h - corner_side),
                Corner::BottomRight => (w - corner_side, h - corner_side),
            };
            CornerPiece {
                corner,
                rect: Rect::new(x, y, corner_side, corner_side),
                center,
                clear_radius: band,
                solid_radius: band + band * (1.0 - FADE_START),
            }
        })
        .collect();

    BandLayout {
        band,
        band_pixels,
        edges: rects,
        corners,
    }
}

/// The plain variant: one opaque bar per lit edge. Top and bottom run the
/// full width; left and right fill between them, so no two bars overlap.
pub fn strips(size: (f64, f64), scale: f64, width: f32, edges: Edges) -> Vec<EdgeRect> {
    let (w, h) = size;
    let (band, _) = band_points(size, scale, width);
    let top = if edges.top { band } else { 0.0 };
    let bottom = if edges.bottom { h - band } else { h };
    Edge::ALL
        .into_iter()
        .filter(|edge| edges.has(*edge))
        .map(|edge| {
            let rect = match edge {
                Edge::Top => Rect::new(0.0, 0.0, w, band),
                Edge::Bottom => Rect::new(0.0, h - band, w, band),
                Edge::Left => Rect::new(0.0, top, band, bottom - top),
                Edge::Right => Rect::new(w - band, top, band, bottom - top),
            };
            EdgeRect { edge, rect }
        })
        .filter(|strip| has_area(&strip.rect))
        .collect()
}

/// The light's strength at one point (a pixel's centre), 0 to 1, for a
/// presenter that draws pixels (plan 263 R8, Windows' layered windows): 0
/// inside the rounded hole the band leaves, full from 40 % of the band in
/// from the hole out to the screen edge, a straight ramp between. The hole
/// is inset one band on each lit edge, its corners rounded with a radius of
/// one band where both edges are lit, as [`band_layout`] draws it.
pub fn band_coverage(point: (f64, f64), size: (f64, f64), band: f64, edges: Edges) -> f32 {
    if band <= 0.0 {
        return 0.0;
    }
    let (w, h) = size;
    let left = if edges.left { band } else { f64::NEG_INFINITY };
    let right = if edges.right { w - band } else { f64::INFINITY };
    let top = if edges.top { band } else { f64::NEG_INFINITY };
    let bottom = if edges.bottom {
        h - band
    } else {
        f64::INFINITY
    };
    let (x, y) = point;
    // A rounded corner of the hole, where both its edges are lit.
    let corner = |lit: bool, cx: f64, cy: f64, inside: bool| -> Option<f64> {
        (lit && inside).then(|| (((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - band).max(0.0))
    };
    let distance = corner(
        edges.top && edges.left,
        left + band,
        top + band,
        x < left + band && y < top + band,
    )
    .or_else(|| {
        corner(
            edges.top && edges.right,
            right - band,
            top + band,
            x > right - band && y < top + band,
        )
    })
    .or_else(|| {
        corner(
            edges.bottom && edges.left,
            left + band,
            bottom - band,
            x < left + band && y > bottom - band,
        )
    })
    .or_else(|| {
        corner(
            edges.bottom && edges.right,
            right - band,
            bottom - band,
            x > right - band && y > bottom - band,
        )
    })
    .unwrap_or_else(|| {
        let dx = (left - x).max(x - right).max(0.0);
        let dy = (top - y).max(y - bottom).max(0.0);
        (dx * dx + dy * dy).sqrt()
    });
    (distance / (band * (1.0 - FADE_START))).clamp(0.0, 1.0) as f32
}

/// The rectangles a pixel-drawing presenter (Windows, plan 263 R8) fills
/// with [`band_coverage`], one per lit edge, so that every lit pixel lies
/// in one: top and bottom run the full width and are two bands deep where
/// a rounded inside corner reaches (its fade spans two bands); left and
/// right fill between them. `size` and `band` are in pixels.
pub fn coverage_strips(size: (f64, f64), band: f64, edges: Edges) -> Vec<EdgeRect> {
    let (w, h) = size;
    let rounded = |a: bool, b: bool| a && b;
    let top_depth = if rounded(edges.top, edges.left) || rounded(edges.top, edges.right) {
        2.0 * band
    } else {
        band
    };
    let bottom_depth = if rounded(edges.bottom, edges.left) || rounded(edges.bottom, edges.right) {
        2.0 * band
    } else {
        band
    };
    let top = if edges.top { top_depth } else { 0.0 };
    let bottom = if edges.bottom { h - bottom_depth } else { h };
    Edge::ALL
        .into_iter()
        .filter(|edge| edges.has(*edge))
        .map(|edge| {
            let rect = match edge {
                Edge::Top => Rect::new(0.0, 0.0, w, top_depth),
                Edge::Bottom => Rect::new(0.0, h - bottom_depth, w, bottom_depth),
                Edge::Left => Rect::new(0.0, top, band, (bottom - top).max(0.0)),
                Edge::Right => Rect::new(w - band, top, band, (bottom - top).max(0.0)),
            };
            EdgeRect { edge, rect }
        })
        // At the widest band the side strips can be squeezed out between
        // the top and bottom ones: none is made (Windows would otherwise
        // keep an old window for it on screen; Neon review of #3133).
        .filter(|strip| has_area(&strip.rect))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring_light::settings::MAX_WIDTH;

    const SCREEN: (f64, f64) = (1512.0, 982.0);

    fn only(edge: Edge) -> Edges {
        Edges {
            top: edge == Edge::Top,
            left: edge == Edge::Left,
            right: edge == Edge::Right,
            bottom: edge == Edge::Bottom,
        }
    }

    #[test]
    fn four_edges_at_1x() {
        let layout = band_layout(SCREEN, 1.0, 0.06, Edges::ALL);
        // 6 % of 982 is 58.92, rounded to 59 pixels at 1x.
        assert_eq!(layout.band_pixels, 59);
        assert_eq!(layout.band, 59.0);
        assert_eq!(layout.edges.len(), 4);
        assert_eq!(layout.corners.len(), 4);
        let top = layout.edges[0];
        assert_eq!(top.edge, Edge::Top);
        assert_eq!(top.rect, Rect::new(118.0, 0.0, 1512.0 - 236.0, 59.0));
        let right = layout.edges[2];
        assert_eq!(right.edge, Edge::Right);
        assert_eq!(
            right.rect,
            Rect::new(1512.0 - 59.0, 118.0, 59.0, 982.0 - 236.0)
        );
        let bottom_right = layout.corners[3];
        assert_eq!(bottom_right.corner, Corner::BottomRight);
        assert_eq!(
            bottom_right.rect,
            Rect::new(1512.0 - 118.0, 982.0 - 118.0, 118.0, 118.0)
        );
        assert_eq!(bottom_right.center, (1512.0 - 118.0, 982.0 - 118.0));
        assert_eq!(bottom_right.clear_radius, 59.0);
        assert!((bottom_right.solid_radius - 59.0 * 1.4).abs() < 1e-9);
    }

    #[test]
    fn four_edges_at_2x_snap_to_device_pixels() {
        let layout = band_layout(SCREEN, 2.0, 0.06, Edges::ALL);
        // 58.92 points is 117.84 pixels at 2x, rounded to 118: 59 points.
        assert_eq!(layout.band_pixels, 118);
        assert_eq!(layout.band, 59.0);
        let odd = band_layout((1000.0, 1001.0), 2.0, 0.0625, Edges::ALL);
        // 62.5 points at 2x is exactly 125 pixels: a half point.
        assert_eq!(odd.band_pixels, 125);
        assert_eq!(odd.band, 62.5);
        let at_1x = band_layout((1000.0, 1001.0), 1.0, 0.0625, Edges::ALL);
        assert_eq!(at_1x.band_pixels, 63, "62.5 rounds to a whole pixel at 1x");
    }

    #[test]
    fn one_edge_runs_corner_to_corner_with_no_corner_pieces() {
        for scale in [1.0, 2.0] {
            let layout = band_layout(SCREEN, scale, 0.10, only(Edge::Left));
            assert!(layout.corners.is_empty());
            assert_eq!(layout.edges.len(), 1);
            let left = layout.edges[0];
            assert_eq!(left.edge, Edge::Left);
            assert_eq!(left.rect.x, 0.0);
            assert_eq!(left.rect.y, 0.0);
            assert_eq!(left.rect.height, 982.0);
            assert_eq!(left.rect.width, layout.band);
        }
        let bottom = band_layout(SCREEN, 2.0, 0.10, only(Edge::Bottom));
        assert_eq!(
            bottom.edges[0].rect,
            Rect::new(0.0, 982.0 - 98.0, 1512.0, 98.0)
        );
    }

    #[test]
    fn a_corner_only_where_both_its_edges_are_lit() {
        let edges = Edges {
            top: true,
            left: true,
            right: false,
            bottom: false,
        };
        let layout = band_layout(SCREEN, 1.0, 0.06, edges);
        assert_eq!(layout.corners.len(), 1);
        assert_eq!(layout.corners[0].corner, Corner::TopLeft);
        let top = layout.edges[0].rect;
        assert_eq!(top.x, 118.0, "starts after the rounded corner");
        assert_eq!(top.x + top.width, 1512.0, "runs to the unlit side's corner");
    }

    #[test]
    fn the_width_reads_the_short_side_in_either_orientation() {
        let landscape = band_layout((1920.0, 1080.0), 1.0, 0.10, Edges::ALL);
        let portrait = band_layout((1080.0, 1920.0), 1.0, 0.10, Edges::ALL);
        assert_eq!(landscape.band, 108.0);
        assert_eq!(portrait.band, 108.0);
    }

    #[test]
    fn a_bad_scale_reads_as_1x_and_a_tiny_band_is_one_pixel() {
        assert_eq!(
            band_layout(SCREEN, 0.0, 0.06, Edges::ALL),
            band_layout(SCREEN, 1.0, 0.06, Edges::ALL)
        );
        assert_eq!(
            band_layout(SCREEN, f64::NAN, 0.06, Edges::ALL).band_pixels,
            59
        );
        assert_eq!(
            band_layout((10.0, 10.0), 1.0, 0.02, Edges::ALL).band_pixels,
            1
        );
    }

    #[test]
    fn strips_never_overlap() {
        let bars = strips((1920.0, 1080.0), 1.0, 0.05, Edges::ALL);
        assert_eq!(bars.len(), 4);
        assert_eq!(bars[0].rect, Rect::new(0.0, 0.0, 1920.0, 54.0));
        assert_eq!(bars[1].rect, Rect::new(0.0, 54.0, 54.0, 1080.0 - 108.0));
        assert_eq!(bars[2].rect, Rect::new(1866.0, 54.0, 54.0, 1080.0 - 108.0));
        assert_eq!(bars[3].rect, Rect::new(0.0, 1026.0, 1920.0, 54.0));
        let sides = strips(
            (1920.0, 1080.0),
            2.0,
            0.05,
            Edges {
                top: false,
                left: true,
                right: true,
                bottom: false,
            },
        );
        assert_eq!(sides.len(), 2);
        assert_eq!(sides[0].rect, Rect::new(0.0, 0.0, 54.0, 1080.0));
    }

    #[test]
    fn coverage_is_clear_in_the_middle_and_full_at_a_lit_edge() {
        let size = (1000.0, 600.0);
        let band = 50.0;
        assert_eq!(band_coverage((500.0, 300.0), size, band, Edges::ALL), 0.0);
        assert_eq!(band_coverage((500.0, 0.5), size, band, Edges::ALL), 1.0);
        assert_eq!(band_coverage((500.0, 30.0), size, band, Edges::ALL), 1.0);
        // Half way down the 40 % ramp: 10 points into the hole's side.
        let ramp = band_coverage((500.0, 40.0), size, band, Edges::ALL);
        assert!((ramp - 0.5).abs() < 1e-6, "{ramp}");
        assert_eq!(band_coverage((500.0, 50.0), size, band, Edges::ALL), 0.0);
    }

    #[test]
    fn coverage_is_clear_along_an_unlit_edge_and_rounded_at_a_lit_corner() {
        let size = (1000.0, 600.0);
        let band = 50.0;
        let top_only = Edges {
            top: true,
            left: false,
            right: false,
            bottom: false,
        };
        assert_eq!(band_coverage((500.0, 599.5), size, band, top_only), 0.0);
        assert_eq!(band_coverage((0.5, 0.5), size, band, top_only), 1.0);
        // The screen corner is full; just inside the hole's rounded corner
        // the light still reaches (the corner is rounded, not square).
        assert_eq!(band_coverage((0.5, 0.5), size, band, Edges::ALL), 1.0);
        let inner = band_coverage((52.0, 52.0), size, band, Edges::ALL);
        assert!(inner > 0.0, "{inner}");
        assert_eq!(band_coverage((100.0, 100.0), size, band, Edges::ALL), 0.0);
    }

    /// Neon review 4: every pixel the band lights lies in a strip, the
    /// rounded inside corners' fade included, for every edge set.
    #[test]
    fn the_coverage_strips_hold_every_lit_pixel() {
        let size = (200.0, 120.0);
        let band = 20.0;
        let sets = [
            Edges::ALL,
            Edges {
                top: true,
                left: true,
                right: false,
                bottom: false,
            },
            Edges {
                top: false,
                left: true,
                right: true,
                bottom: true,
            },
            Edges {
                top: false,
                left: false,
                right: false,
                bottom: true,
            },
        ];
        for edges in sets {
            let strips = coverage_strips(size, band, edges);
            for y in 0..120 {
                for x in 0..200 {
                    let point = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                    if band_coverage(point, size, band, edges) == 0.0 {
                        continue;
                    }
                    assert!(
                        strips.iter().any(|strip| {
                            let r = strip.rect;
                            point.0 >= r.x
                                && point.0 < r.x + r.width
                                && point.1 >= r.y
                                && point.1 < r.y + r.height
                        }),
                        "{edges:?} lit at {point:?} outside every strip"
                    );
                }
            }
        }
    }

    #[test]
    fn coverage_strips_never_overlap_and_round_only_where_both_edges_are_lit() {
        let strips = coverage_strips((200.0, 120.0), 20.0, Edges::ALL);
        assert_eq!(strips[0].rect, Rect::new(0.0, 0.0, 200.0, 40.0));
        assert_eq!(strips[1].rect, Rect::new(0.0, 40.0, 20.0, 40.0));
        let top_only = Edges {
            top: true,
            left: false,
            right: false,
            bottom: false,
        };
        assert_eq!(
            coverage_strips((200.0, 120.0), 20.0, top_only)[0].rect,
            Rect::new(0.0, 0.0, 200.0, 20.0)
        );
    }

    fn overlaps(a: &Rect, b: &Rect) -> bool {
        a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
    }

    /// Neon review of #3133: at the widest band, panels whose short side in
    /// pixels is 2 or 3 past a multiple of four rounded the band up past a
    /// quarter of it, giving strips a negative size and corners that
    /// overlapped. 16" MacBook Pro, 15" MacBook Air, 14" MacBook Pro at
    /// More Space (all 2x), and a 1x panel.
    #[test]
    fn the_widest_band_fits_four_times_across_every_panel() {
        let panels = [
            ((1728.0, 1117.0), 2.0),
            ((1710.0, 1107.0), 2.0),
            ((1800.0, 1169.0), 2.0),
            ((1512.0, 982.0), 1.0),
            ((1117.0, 1728.0), 2.0),
        ];
        let sets = [
            Edges::ALL,
            Edges {
                top: true,
                left: true,
                right: true,
                bottom: false,
            },
        ];
        for (size, scale) in panels {
            for edges in sets {
                let layout = band_layout(size, scale, MAX_WIDTH, edges);
                let short_pixels = (size.0.min(size.1) * scale) as u32;
                assert!(
                    4 * layout.band_pixels <= short_pixels,
                    "{size:?}@{scale}: band {} px",
                    layout.band_pixels
                );
                let mut pieces: Vec<Rect> = layout.edges.iter().map(|strip| strip.rect).collect();
                pieces.extend(layout.corners.iter().map(|piece| piece.rect));
                for (index, piece) in pieces.iter().enumerate() {
                    assert!(
                        piece.width > 0.0 && piece.height > 0.0,
                        "{size:?}@{scale} {edges:?}: {piece:?}"
                    );
                    for other in &pieces[index + 1..] {
                        assert!(
                            !overlaps(piece, other),
                            "{size:?}@{scale} {edges:?}: {piece:?} overlaps {other:?}"
                        );
                    }
                }
                for bar in strips(size, scale, MAX_WIDTH, edges) {
                    assert!(bar.rect.width > 0.0 && bar.rect.height > 0.0, "{bar:?}");
                }
            }
        }
    }

    /// Neon review of #3133: on a 1080 px Windows screen at the widest band
    /// the side strips are squeezed out, so none is made (an empty one kept
    /// an old window on screen), and no two strips overlap.
    #[test]
    fn the_widest_coverage_strips_leave_out_squeezed_sides() {
        let size = (1920.0, 1080.0);
        let band = f64::from(band_layout(size, 1.0, MAX_WIDTH, Edges::ALL).band_pixels);
        assert_eq!(band, 270.0);
        let all = coverage_strips(size, band, Edges::ALL);
        assert_eq!(
            all.iter().map(|strip| strip.edge).collect::<Vec<_>>(),
            vec![Edge::Top, Edge::Bottom]
        );
        for panel in [(2234.0, 3456.0), (2214.0, 3420.0), (2338.0, 3600.0)] {
            let size = (panel.1, panel.0);
            let band = f64::from(band_layout(size, 1.0, MAX_WIDTH, Edges::ALL).band_pixels);
            let strips = coverage_strips(size, band, Edges::ALL);
            for (index, strip) in strips.iter().enumerate() {
                assert!(
                    strip.rect.width > 0.0 && strip.rect.height > 0.0,
                    "{strip:?}"
                );
                for other in &strips[index + 1..] {
                    assert!(!overlaps(&strip.rect, &other.rect), "{strip:?} {other:?}");
                }
            }
        }
    }

    #[test]
    fn the_band_in_pixels_is_at_least_one_and_at_most_a_quarter() {
        assert_eq!(band_pixels(2234.0, 0.25), 558);
        assert_eq!(band_pixels(2236.0, 0.25), 559);
        assert_eq!(band_pixels(982.0, 0.06), 59);
        assert_eq!(band_pixels(10.0, 0.02), 1);
        assert_eq!(
            band_pixels(2.0, 0.25),
            1,
            "a tiny side still gets one pixel"
        );
        assert_eq!(band_pixels(f64::NAN, 0.25), 1);
        assert_eq!(band_pixels(1000.0, f32::NAN), 1);
    }

    #[test]
    fn edge_ids_round_trip() {
        for edge in Edge::ALL {
            assert_eq!(Edge::from_id(edge.id()), Some(edge));
        }
        assert_eq!(Edge::from_id("middle"), None);
    }
}
