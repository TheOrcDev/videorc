//! The outline's geometry (plan 283, owner's pick: a dashed hairline with
//! corner marks), in the desktop's own units with a top-left origin.
//!
//! Every platform strokes the same line segments, so a Mac and a Windows PC
//! draw one picture. The line runs just inside the covered area: viewers can
//! already not see what is there, so the outline never hides anything they can.
//!
//! It has to read on a white page and on a black terminal. So the hairline is
//! light and dark dashes in turn, and each corner mark a light edge with a dark
//! one just inside it: on any background one of the two shows, as a plain line.

use super::{BlindSpot, BlindSpotRect, BlindSpotShape};

/// Sizes at a scale of 1; `scale` multiplies them (Windows' physical pixels).
pub const DASH_WIDTH: f64 = 1.5;
pub const MARK_WIDTH: f64 = 2.0;
/// Each dash's length, light and dark alike.
const DASH: f64 = 5.5;
/// A corner mark's length each way from its corner.
const MARK_ARM: f64 = 14.0;
/// No mark takes more than this share of the way round.
const MARK_SHARE: f64 = 1.0 / 12.0;
/// How far a flattened curve may be from the true one.
const FLATNESS: f64 = 0.1;

pub type Point = (f64, f64);

/// The line pieces to stroke, each an open run of points.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outline {
    pub light: Lines,
    pub dark: Lines,
}

/// One colour's pieces.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lines {
    /// [`DASH_WIDTH`] wide.
    pub dashes: Vec<Vec<Point>>,
    /// [`MARK_WIDTH`] wide.
    pub marks: Vec<Vec<Point>>,
}

impl Outline {
    pub fn is_empty(&self) -> bool {
        self.light.marks.is_empty()
    }
}

/// The outline of `spot`; empty when too little is covered to draw one.
pub fn outline(spot: &BlindSpot, scale: f64) -> Outline {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let edge = |inset: f64| Walk::new(boundary(spot, inset * MARK_WIDTH * scale));
    // The light line, and the dark marks' own, one mark's width inside it.
    let (Some(walk), Some(inner)) = (edge(0.5), edge(1.5)) else {
        return Outline::default();
    };
    let arm = (MARK_ARM * scale).min(walk.length * MARK_SHARE);
    let mut corners: Vec<f64> = walk.corners();
    corners.sort_by(f64::total_cmp);
    let mut drawn = Outline::default();
    for (index, corner) in corners.iter().enumerate() {
        drawn
            .light
            .marks
            .push(walk.piece(corner - arm, corner + arm));
        let next = corners
            .get(index + 1)
            .copied()
            .unwrap_or(corners[0] + walk.length);
        let (from, to) = (corner + arm, next - arm);
        // Dark, light, dark, … dark: whole dashes, an odd number of them, so
        // a dark one always meets the light mark.
        let pairs = ((to - from) / (2.0 * DASH * scale) - 0.5).round().max(0.0);
        let count = 2 * pairs as usize + 1;
        let dash = (to - from) / count as f64;
        for index in 0..count {
            let start = from + index as f64 * dash;
            let lines = if index % 2 == 0 {
                &mut drawn.dark
            } else {
                &mut drawn.light
            };
            lines.dashes.push(walk.piece(start, start + dash));
        }
    }
    let inner_arm = (arm - MARK_WIDTH * scale).max(0.0);
    drawn.dark.marks = inner
        .corners()
        .into_iter()
        .map(|corner| inner.piece(corner - inner_arm, corner + inner_arm))
        .collect();
    drawn
}

/// What an outline can reach on the desktop: the covered area itself.
pub fn bounds(spots: &[BlindSpot]) -> Option<BlindSpotRect> {
    let mut rects = spots
        .iter()
        .map(|spot| spot.covered)
        .filter(|rect| rect.width > 0.0 && rect.height > 0.0);
    let first = rects.next()?;
    Some(rects.fold(first, |all, rect| {
        let x = all.x.min(rect.x);
        let y = all.y.min(rect.y);
        BlindSpotRect {
            x,
            y,
            width: (all.x + all.width).max(rect.x + rect.width) - x,
            height: (all.y + all.height).max(rect.y + rect.height) - y,
        }
    }))
}

/// `rect` in AppKit's screen coordinates, which start at the bottom left of
/// the primary screen and grow upwards. `primary_height` is that screen's,
/// whichever screen `rect` is on.
pub fn appkit_rect(rect: BlindSpotRect, primary_height: f64) -> BlindSpotRect {
    BlindSpotRect {
        y: primary_height - rect.y - rect.height,
        ..rect
    }
}

/// The covered area's edge, `inset` inside it: the camera's shape cut by the
/// covered rectangle, clockwise. Both are convex, so the cut is too.
fn boundary(spot: &BlindSpot, inset: f64) -> Vec<Point> {
    let shrink = |rect: BlindSpotRect| {
        (
            rect.x + inset,
            rect.y + inset,
            rect.x + rect.width - inset,
            rect.y + rect.height - inset,
        )
    };
    let (left, top, right, bottom) = shrink(spot.frame);
    let cut = shrink(spot.covered);
    if right <= left || bottom <= top || cut.2 <= cut.0 || cut.3 <= cut.1 {
        return Vec::new();
    }
    let half = (right - left).min(bottom - top) / 2.0;
    let (rect, radius) = match spot.shape {
        BlindSpotShape::Rectangle => ((left, top, right, bottom), 0.0),
        BlindSpotShape::Rounded { radius } => (
            (left, top, right, bottom),
            (radius - inset).clamp(0.0, half),
        ),
        BlindSpotShape::Circle => {
            let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
            ((x - half, y - half, x + half, y + half), half)
        }
    };
    let mut edge = rounded(rect, radius);
    // The four sides of the covered area, one after another.
    edge = keep(edge, |(x, _)| x - cut.0);
    edge = keep(edge, |(_, y)| y - cut.1);
    edge = keep(edge, |(x, _)| cut.2 - x);
    keep(edge, |(_, y)| cut.3 - y)
}

/// A rounded rectangle as a polygon, clockwise from its top-left arc.
fn rounded((left, top, right, bottom): (f64, f64, f64, f64), radius: f64) -> Vec<Point> {
    if radius < 0.5 {
        return vec![(left, top), (right, top), (right, bottom), (left, bottom)];
    }
    let step = 2.0 * (1.0 - (FLATNESS / radius).min(0.5)).acos();
    let steps = (std::f64::consts::FRAC_PI_2 / step).ceil().max(2.0) as usize;
    let quarter = std::f64::consts::FRAC_PI_2;
    [
        (left + radius, top + radius, 2.0),
        (right - radius, top + radius, 3.0),
        (right - radius, bottom - radius, 0.0),
        (left + radius, bottom - radius, 1.0),
    ]
    .into_iter()
    .flat_map(|(x, y, turn)| {
        (0..=steps).map(move |at| {
            let angle = (turn + at as f64 / steps as f64) * quarter;
            (x + radius * angle.cos(), y + radius * angle.sin())
        })
    })
    .collect()
}

/// The part of a convex polygon where `inside` is not negative.
fn keep(polygon: Vec<Point>, inside: impl Fn(Point) -> f64) -> Vec<Point> {
    let mut kept = Vec::with_capacity(polygon.len() + 2);
    for (index, &from) in polygon.iter().enumerate() {
        let to = polygon[(index + 1) % polygon.len()];
        let (a, b) = (inside(from), inside(to));
        if a >= 0.0 {
            kept.push(from);
        }
        if (a > 0.0 && b < 0.0) || (a < 0.0 && b > 0.0) {
            let t = a / (a - b);
            kept.push((from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t));
        }
    }
    kept
}

/// A closed edge measured along its length.
struct Walk {
    points: Vec<Point>,
    /// How far along each point is; the last is the whole way round.
    at: Vec<f64>,
    length: f64,
}

impl Walk {
    fn new(mut points: Vec<Point>) -> Option<Self> {
        let distance = |a: Point, b: Point| (b.0 - a.0).hypot(b.1 - a.1);
        points.dedup_by(|a, b| distance(*a, *b) < 1e-6);
        // A curve that ends where it began: the edge is closed below.
        if points.len() > 1 && distance(points[0], points[points.len() - 1]) < 1e-6 {
            points.pop();
        }
        if points.len() < 3 {
            return None;
        }
        points.push(points[0]);
        let mut at = vec![0.0];
        for pair in points.windows(2) {
            at.push(at[at.len() - 1] + distance(pair[0], pair[1]));
        }
        let length = at[at.len() - 1];
        (length > 1.0).then_some(Self { points, at, length })
    }

    /// Where the edge comes closest to its own bounding box's four corners: a
    /// rectangle's corners, and the diagonal points of a circle.
    fn corners(&self) -> Vec<f64> {
        let fold = |pick: fn(f64, f64) -> f64, of: fn(&Point) -> f64| {
            self.points.iter().map(of).reduce(pick).unwrap_or_default()
        };
        let (left, right) = (fold(f64::min, |p| p.0), fold(f64::max, |p| p.0));
        let (top, bottom) = (fold(f64::min, |p| p.1), fold(f64::max, |p| p.1));
        [(left, top), (right, top), (right, bottom), (left, bottom)]
            .into_iter()
            .map(|corner| self.closest(corner))
            .collect()
    }

    fn closest(&self, to: Point) -> f64 {
        let mut best = (f64::INFINITY, 0.0);
        for (index, pair) in self.points.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let span = self.at[index + 1] - self.at[index];
            if span <= 0.0 {
                continue;
            }
            let along = ((to.0 - a.0) * (b.0 - a.0) + (to.1 - a.1) * (b.1 - a.1)) / span;
            let along = along.clamp(0.0, span);
            let t = along / span;
            let near = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            let away = (to.0 - near.0).hypot(to.1 - near.1);
            if away < best.0 - 1e-9 {
                best = (away, self.at[index] + along);
            }
        }
        best.1
    }

    fn point(&self, at: f64) -> Point {
        let at = at.rem_euclid(self.length);
        let index = self.at.partition_point(|start| *start <= at).max(1) - 1;
        let index = index.min(self.points.len() - 2);
        let span = (self.at[index + 1] - self.at[index]).max(1e-9);
        let t = ((at - self.at[index]) / span).clamp(0.0, 1.0);
        let (a, b) = (self.points[index], self.points[index + 1]);
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    }

    /// The run from `from` to `to`, round the start when it has to. A curve's
    /// point right beside an end is left out: a line that turns there has no
    /// clean end.
    fn piece(&self, from: f64, to: f64) -> Vec<Point> {
        let beside = (to - from) * 0.15;
        let mut run = vec![self.point(from)];
        for lap in -1..=1 {
            let lap = f64::from(lap) * self.length;
            for (index, at) in self.at[..self.at.len() - 1].iter().enumerate() {
                let at = at + lap;
                if at > from + beside && at < to - beside {
                    run.push(self.points[index]);
                }
            }
        }
        run.push(self.point(to));
        run
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> BlindSpotRect {
        BlindSpotRect {
            x,
            y,
            width,
            height,
        }
    }

    fn spot(frame: BlindSpotRect, covered: BlindSpotRect, shape: BlindSpotShape) -> BlindSpot {
        BlindSpot {
            frame,
            covered,
            shape,
        }
    }

    const BOX: BlindSpotRect = BlindSpotRect {
        x: -900.0,
        y: 40.0,
        width: 320.0,
        height: 180.0,
    };
    const SHAPES: [BlindSpotShape; 3] = [
        BlindSpotShape::Rectangle,
        BlindSpotShape::Rounded { radius: 30.0 },
        BlindSpotShape::Circle,
    ];

    fn length(run: &[Point]) -> f64 {
        run.windows(2)
            .map(|pair| (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1))
            .sum()
    }

    fn runs(outline: &Outline) -> impl Iterator<Item = &Vec<Point>> {
        let Outline { light, dark } = outline;
        [&light.dashes, &light.marks, &dark.dashes, &dark.marks]
            .into_iter()
            .flatten()
    }

    /// The whole stroke stays over what viewers can't see.
    #[test]
    fn nothing_is_drawn_outside_the_covered_area() {
        for shape in SHAPES {
            for covered in [BOX, rect(-900.0, 40.0, 250.0, 100.0)] {
                for scale in [1.0, 1.5, 2.0] {
                    let drawn = outline(&spot(BOX, covered, shape), scale);
                    assert!(!drawn.is_empty());
                    let reach = MARK_WIDTH / 2.0 * scale - 1e-6;
                    for point in runs(&drawn).flatten() {
                        assert!(
                            point.0 - reach >= covered.x
                                && point.1 - reach >= covered.y
                                && point.0 + reach <= covered.x + covered.width
                                && point.1 + reach <= covered.y + covered.height,
                            "{shape:?} {point:?}"
                        );
                        if shape == BlindSpotShape::Circle {
                            let from_middle = (point.0 + 740.0).hypot(point.1 - 130.0);
                            assert!(from_middle + reach <= 90.0 + 0.2, "{from_middle}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_rectangle_has_a_mark_on_every_corner_and_even_dashes_between() {
        let drawn = outline(&spot(BOX, BOX, BlindSpotShape::Rectangle), 1.0);
        assert_eq!((drawn.light.marks.len(), drawn.dark.marks.len()), (4, 4));
        for mark in &drawn.light.marks {
            assert_eq!(mark.len(), 3, "an L: {mark:?}");
            assert!((length(mark) - 2.0 * MARK_ARM).abs() < 1e-6);
        }
        let inset = MARK_WIDTH / 2.0;
        let corners: Vec<Point> = drawn.light.marks.iter().map(|mark| mark[1]).collect();
        for corner in [
            (-900.0 + inset, 40.0 + inset),
            (-580.0 - inset, 40.0 + inset),
            (-580.0 - inset, 220.0 - inset),
            (-900.0 + inset, 220.0 - inset),
        ] {
            assert!(
                corners
                    .iter()
                    .any(|at| (at.0 - corner.0).hypot(at.1 - corner.1) < 1e-6),
                "{corner:?} in {corners:?}"
            );
        }
        let dashes = || drawn.light.dashes.iter().chain(&drawn.dark.dashes);
        assert!(dashes().count() > 100, "{}", dashes().count());
        for dash in dashes() {
            assert!((length(dash) / DASH - 1.0).abs() < 0.1, "{dash:?}");
        }
        // In turn along each of the four sides, a dark one at both ends.
        assert_eq!(
            drawn.dark.dashes.len(),
            drawn.light.dashes.len() + 4,
            "dark ones end every side"
        );
        // Light and dark together leave no hole in the line.
        let all: f64 = dashes().map(|dash| length(dash)).sum();
        let marks: f64 = drawn.light.marks.iter().map(|mark| length(mark)).sum();
        let around = 2.0 * (BOX.width + BOX.height) - 8.0 * inset;
        assert!((all + marks - around).abs() < 1e-6);
    }

    #[test]
    fn a_circle_has_its_marks_on_the_diagonals() {
        let drawn = outline(&spot(BOX, BOX, BlindSpotShape::Circle), 1.0);
        assert_eq!(drawn.light.marks.len(), 4);
        for mark in drawn.light.marks.iter().chain(&drawn.dark.marks) {
            let middle = mark[mark.len() / 2];
            let (dx, dy) = ((middle.0 + 740.0).abs(), (middle.1 - 130.0).abs());
            assert!((dx - dy).abs() < 6.0, "{middle:?}");
        }
    }

    #[test]
    fn no_dash_turns_right_beside_its_end() {
        for shape in SHAPES {
            for run in runs(&outline(&spot(BOX, BOX, shape), 1.0)) {
                // Never the same point twice: that piece has no direction.
                assert!(run.windows(2).all(|pair| length(pair) > 0.01), "{run:?}");
                for end in [&run[..2], &run[run.len() - 2..]] {
                    let share = length(end) / length(run);
                    assert!(share > 0.14, "{shape:?}: {run:?}");
                }
            }
        }
    }

    #[test]
    fn a_shape_cut_by_the_screens_edge_is_closed_along_it() {
        // The right half of the circle hangs off the screen.
        let covered = rect(-900.0, 40.0, 160.0, 180.0);
        let drawn = outline(&spot(BOX, covered, BlindSpotShape::Circle), 1.0);
        let edge = -740.0 - MARK_WIDTH / 2.0;
        let along = runs(&drawn)
            .flatten()
            .filter(|point| (point.0 - edge).abs() < 1e-6)
            .count();
        assert!(along > 10, "only {along} points on the cut");
    }

    #[test]
    fn a_sliver_or_a_bad_number_draws_nothing() {
        for covered in [
            rect(-900.0, 40.0, 3.0, 180.0),
            rect(-900.0, 40.0, 0.0, 0.0),
            rect(f64::NAN, 40.0, 100.0, 100.0),
        ] {
            let drawn = outline(&spot(BOX, covered, BlindSpotShape::Rectangle), 1.0);
            assert!(drawn.is_empty(), "{covered:?}");
        }
        let small = rect(0.0, 0.0, 24.0, 24.0);
        assert!(!outline(&spot(small, small, BlindSpotShape::Circle), 1.0).is_empty());
    }

    /// A 1512x982 main screen, a taller one to its right set 200 points
    /// higher, and one below: AppKit puts them at y -900 + ... from the main
    /// screen's own bottom, never from their own.
    #[test]
    fn appkit_measures_every_screen_from_the_main_ones_bottom() {
        let main = 982.0;
        let at = |rect| appkit_rect(rect, main);
        assert_eq!(
            at(rect(0.0, 0.0, 1512.0, 982.0)),
            rect(0.0, 0.0, 1512.0, 982.0)
        );
        assert_eq!(
            at(rect(10.0, 20.0, 100.0, 50.0)),
            rect(10.0, 912.0, 100.0, 50.0)
        );
        // Right of it, its top 200 points above the main screen's top.
        let tall = rect(1512.0, -200.0, 2560.0, 1440.0);
        assert_eq!(at(tall), rect(1512.0, -258.0, 2560.0, 1440.0));
        // Below: all of it under the main screen's bottom, so below zero.
        let below = rect(0.0, 982.0, 1920.0, 1080.0);
        assert_eq!(at(below), rect(0.0, -1080.0, 1920.0, 1080.0));
    }

    #[test]
    fn bounds_hold_every_spot() {
        assert_eq!(bounds(&[]), None);
        let far = rect(100.0, -50.0, 10.0, 10.0);
        let both = bounds(&[
            spot(BOX, BOX, BlindSpotShape::Rectangle),
            spot(far, far, BlindSpotShape::Circle),
        ]);
        assert_eq!(both, Some(rect(-900.0, -50.0, 1010.0, 270.0)));
    }
}
