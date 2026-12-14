//! Pointer recede (plan 263 R7, owner Q9): the light softens within about
//! 120 px of the pointer, as Apple's Edge Light recedes from it, so the band
//! never glares over what the streamer points at. Pure: where the pointer
//! is against the lit band, in the screen's top-left points.

use super::geometry::{Edge, Rect};
use super::settings::Edges;

/// How far from the band the pointer starts to soften it, in points.
pub const REACH: f64 = 120.0;
/// Inside this distance of the pointer the light is fully clear.
pub const CLEAR_RADIUS: f64 = 48.0;
/// Where the softening ends: full light again.
pub const SOFT_RADIUS: f64 = REACH;

/// The lit band's inner edge on each lit side, for a screen of `size`
/// points with a band `band` points wide.
fn band_rects(size: (f64, f64), band: f64, edges: Edges) -> Vec<Rect> {
    let (w, h) = size;
    Edge::ALL
        .into_iter()
        .filter(|edge| edges.has(*edge))
        .map(|edge| match edge {
            Edge::Top => Rect::new(0.0, 0.0, w, band),
            Edge::Bottom => Rect::new(0.0, h - band, w, band),
            Edge::Left => Rect::new(0.0, 0.0, band, h),
            Edge::Right => Rect::new(w - band, 0.0, band, h),
        })
        .collect()
}

fn distance_to(rect: Rect, point: (f64, f64)) -> f64 {
    let dx = (rect.x - point.0)
        .max(point.0 - (rect.x + rect.width))
        .max(0.0);
    let dy = (rect.y - point.1)
        .max(point.1 - (rect.y + rect.height))
        .max(0.0);
    (dx * dx + dy * dy).sqrt()
}

/// Where the light recedes around the pointer, or `None` when the pointer
/// is off this screen or farther than [`REACH`] from every lit edge (then
/// the light is whole, and nothing is drawn per move).
pub fn recede_at(
    size: (f64, f64),
    band: f64,
    edges: Edges,
    pointer: Option<(f64, f64)>,
) -> Option<(f64, f64)> {
    let pointer = pointer?;
    let (w, h) = size;
    if !(0.0..=w).contains(&pointer.0) || !(0.0..=h).contains(&pointer.1) {
        return None;
    }
    band_rects(size, band, edges)
        .into_iter()
        .any(|rect| distance_to(rect, pointer) <= REACH)
        .then_some(pointer)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f64, f64) = (1512.0, 982.0);

    #[test]
    fn the_middle_of_the_screen_leaves_the_light_whole() {
        assert_eq!(
            recede_at(SCREEN, 59.0, Edges::ALL, Some((756.0, 491.0))),
            None
        );
        assert_eq!(recede_at(SCREEN, 59.0, Edges::ALL, None), None);
    }

    #[test]
    fn near_a_lit_edge_it_recedes_around_the_pointer() {
        let on_band = (756.0, 20.0);
        assert_eq!(
            recede_at(SCREEN, 59.0, Edges::ALL, Some(on_band)),
            Some(on_band)
        );
        // 59 + 120 = 179 points from the top: still in reach.
        let near = (756.0, 179.0);
        assert_eq!(recede_at(SCREEN, 59.0, Edges::ALL, Some(near)), Some(near));
        assert_eq!(
            recede_at(SCREEN, 59.0, Edges::ALL, Some((756.0, 180.5))),
            None
        );
    }

    #[test]
    fn an_unlit_edge_or_another_screen_does_not() {
        let top_only = Edges {
            top: true,
            left: false,
            right: false,
            bottom: false,
        };
        assert_eq!(
            recede_at(SCREEN, 59.0, top_only, Some((756.0, 970.0))),
            None
        );
        assert_eq!(
            recede_at(SCREEN, 59.0, Edges::ALL, Some((-5.0, 20.0))),
            None
        );
        assert_eq!(
            recede_at(SCREEN, 59.0, Edges::ALL, Some((1600.0, 20.0))),
            None
        );
    }
}
