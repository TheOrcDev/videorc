//! The outline as pixels, for a platform that shows a window by handing the
//! system a bitmap (Windows). Premultiplied BGRA, top-down; only pixels near
//! a line are touched, so a big, empty box costs little.

use super::outline::{DASH_WIDTH, Lines, MARK_WIDTH, Outline, Point};

/// White and black, a little see-through.
pub const LIGHT_ALPHA: f64 = 0.95;
pub const DARK_ALPHA: f64 = 0.7;

/// `outline` drawn into a `width` by `height` bitmap whose top-left pixel is
/// at `origin` on the desktop, one desktop unit per pixel.
pub fn draw(outline: &Outline, origin: Point, (width, height): (u32, u32), scale: f64) -> Vec<u8> {
    let (width, height) = (width as usize, height as usize);
    let cover = |lines: &Lines| {
        let mut cover = vec![0.0_f32; width * height];
        for (runs, thickness) in [(&lines.dashes, DASH_WIDTH), (&lines.marks, MARK_WIDTH)] {
            let radius = thickness * scale / 2.0;
            for run in runs {
                let place = |point: Point| (point.0 - origin.0, point.1 - origin.1);
                for (index, pair) in run.windows(2).enumerate() {
                    let ends = (place(pair[0]), place(pair[1]));
                    let square = (index == 0, index + 2 == run.len());
                    stroke(&mut cover, (width, height), ends, square, radius);
                }
            }
        }
        cover
    };
    let (light, dark) = (cover(&outline.light), cover(&outline.dark));
    let mut pixels = vec![0_u8; width * height * 4];
    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let light = f64::from(light[index]) * LIGHT_ALPHA;
        // Light lies over dark; premultiplied, white is its own alpha.
        let alpha = light + f64::from(dark[index]) * DARK_ALPHA * (1.0 - light);
        let white = (light * 255.0).round() as u8;
        *pixel = [white, white, white, (alpha * 255.0).round() as u8];
    }
    pixels
}

/// Each pixel's cover by a line, kept where it is the largest: a run's joined
/// pieces never add up to more than one line. An end is `square` where the run
/// ends, and round where the next piece joins on.
fn stroke(
    cover: &mut [f32],
    (width, height): (usize, usize),
    (from, to): (Point, Point),
    square: (bool, bool),
    radius: f64,
) {
    let reach = radius + 1.0;
    let span = |a: f64, b: f64, size: usize| {
        let start = (a.min(b) - reach).floor().clamp(0.0, size as f64) as usize;
        let end = (a.max(b) + reach).ceil().clamp(0.0, size as f64) as usize;
        start..end
    };
    let length = (to.0 - from.0).hypot(to.1 - from.1).max(1e-6);
    let (dx, dy) = ((to.0 - from.0) / length, (to.1 - from.1) / length);
    for y in span(from.1, to.1, height) {
        for x in span(from.0, to.0, width) {
            let (px, py) = (x as f64 + 0.5 - from.0, y as f64 + 0.5 - from.1);
            let (along, aside) = (px * dx + py * dy, (px * dy - py * dx).abs());
            // How far past the nearer end, and whether that end is square.
            let (past, square) = if along < 0.0 {
                (-along, square.0)
            } else {
                ((along - length).max(0.0), square.1)
            };
            let covered = if square {
                let left = if past > 0.0 {
                    (0.5 - past).max(0.0)
                } else {
                    1.0
                };
                (radius + 0.5 - aside).clamp(0.0, 1.0) * left
            } else {
                (radius + 0.5 - aside.hypot(past)).clamp(0.0, 1.0)
            };
            let at = &mut cover[y * width + x];
            *at = at.max(covered as f32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blind_spots::outline::outline;
    use crate::blind_spots::{BlindSpot, BlindSpotRect, BlindSpotShape};

    fn drawn(shape: BlindSpotShape, scale: f64) -> (Vec<u8>, usize, usize) {
        let rect = BlindSpotRect {
            x: -400.0,
            y: 30.0,
            width: 240.0,
            height: 160.0,
        };
        let spot = BlindSpot {
            frame: rect,
            covered: rect,
            shape,
        };
        let pixels = draw(&outline(&spot, scale), (-400.0, 30.0), (240, 160), scale);
        (pixels, 240, 160)
    }

    fn alpha(pixels: &[u8], width: usize, x: usize, y: usize) -> u8 {
        pixels[(y * width + x) * 4 + 3]
    }

    #[test]
    fn the_middle_is_clear_and_the_edge_is_drawn() {
        for shape in [
            BlindSpotShape::Rectangle,
            BlindSpotShape::Rounded { radius: 24.0 },
            BlindSpotShape::Circle,
        ] {
            let (pixels, width, height) = drawn(shape, 1.0);
            for y in height / 2 - 40..height / 2 + 40 {
                for x in width / 2 - 40..width / 2 + 40 {
                    assert_eq!(alpha(&pixels, width, x, y), 0, "{shape:?} at {x},{y}");
                }
            }
            let inked = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] > 0)
                .count();
            let share = inked as f64 / (width * height) as f64;
            assert!((0.01..0.12).contains(&share), "{shape:?}: {share}");
        }
    }

    #[test]
    fn a_corner_mark_is_light_with_a_dark_edge_inside_it() {
        // Straight down through the top-left corner mark, 8 pixels in.
        let (pixels, width, _) = drawn(BlindSpotShape::Rectangle, 1.0);
        let column: Vec<[u8; 4]> = (0..8)
            .map(|y| pixels[(y * width + 8) * 4..][..4].try_into().unwrap())
            .collect();
        let light = |p: &[u8; 4]| p[0] > 230 && p[3] > 230;
        let dark = |p: &[u8; 4]| p[0] < 30 && p[3] > 160;
        assert!(column[..2].iter().all(light), "{column:?}");
        assert!(column[2..4].iter().all(dark), "{column:?}");
        assert!(column[5..].iter().all(|p| p[3] == 0), "{column:?}");
    }

    /// Along the top edge, on white and on black alike, dashes and gaps.
    #[test]
    fn the_hairline_shows_on_white_and_on_black() {
        let (pixels, width, _) = drawn(BlindSpotShape::Rectangle, 1.0);
        for page in [0.0, 255.0] {
            let seen: Vec<bool> = (30..width - 30)
                .map(|x| {
                    let at = (width + x) * 4;
                    let (value, alpha) = (f64::from(pixels[at]), f64::from(pixels[at + 3]));
                    let over = value + page * (1.0 - alpha / 255.0);
                    (over - page).abs() > 80.0
                })
                .collect();
            let share = seen.iter().filter(|seen| **seen).count() as f64 / seen.len() as f64;
            assert!((0.3..0.7).contains(&share), "on {page}: {share}");
            let turns = seen.windows(2).filter(|pair| pair[0] != pair[1]).count();
            assert!(turns > 24, "on {page}: only {turns} turns");
        }
    }

    #[test]
    fn pixels_are_premultiplied_and_the_picture_is_symmetric() {
        for scale in [1.0, 1.5, 2.0] {
            let (pixels, width, height) = drawn(BlindSpotShape::Circle, scale);
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[..3].iter().all(|c| *c <= p[3]))
            );
            let half = |rows: std::ops::Range<usize>| -> u64 {
                rows.flat_map(|y| (0..width).map(move |x| (x, y)))
                    .map(|(x, y)| u64::from(alpha(&pixels, width, x, y)))
                    .sum()
            };
            let (top, bottom) = (half(0..height / 2), half(height / 2..height));
            let apart = top.abs_diff(bottom) as f64 / top.max(1) as f64;
            assert!(apart < 0.03, "at {scale}: {top} and {bottom}");
        }
    }
}
